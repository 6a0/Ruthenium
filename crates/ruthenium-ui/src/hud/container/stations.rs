//! The beacon's, the brewing stand's, the enchanting table's, the grindstone's, the
//! mounts' and the lectern's screens, as vanilla draws what they add to a container
//! screen (`BeaconScreen`, `BrewingStandScreen`, `EnchantmentScreen`,
//! `GrindstoneScreen`, `AbstractMountInventoryScreen`) or draw instead
//! (`LecternScreen`'s `BookViewScreen`).
//!
//! Not drawn here: the enchanting table's book (from [`StationView::book`]) and the
//! mount beside its slots, models the renderer draws in their boxes (`ruthenium-render`'s
//! `hud`). Not drawn at all: the enchanting table's Standard Galactic words when the
//! window has no `minecraft:alt` font.

use std::sync::{Arc, LazyLock};

use ruthenium_assets::Font;
use ruthenium_javamath::random::JavaRandom;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::{Lang, Style};
use ruthenium_sim::item::{EquipmentSlot, Stack};
use ruthenium_sim::menu::{Kind, Rule, stations as menus};
use ruthenium_sim::session::{Button, ButtonKind, StationView};

use super::super::text::{HudMemory, TextLine, Wrap};
use super::super::{HudLayout, HudSprites, WHITE, text_width};
use super::ContainerDraw;
use crate::draw::SpriteInfo;

/// `BrewingStandScreen.BUBBLELENGTHS`.
const BUBBLES: [i32; 7] = [29, 24, 20, 16, 11, 6, 0];
/// The beacon's labels' colour (`-2039584`).
const BEACON_LABEL: u32 = 0xFFE0_E0E0;

/// `EnchantmentNames.words`.
const WORDS: &[&str] = &[
    "the",
    "elder",
    "scrolls",
    "klaatu",
    "berata",
    "niktu",
    "xyzzy",
    "bless",
    "curse",
    "light",
    "darkness",
    "fire",
    "air",
    "earth",
    "water",
    "hot",
    "dry",
    "cold",
    "wet",
    "ignite",
    "snuff",
    "embiggen",
    "twist",
    "shorten",
    "stretch",
    "fiddle",
    "destroy",
    "imbue",
    "galvanize",
    "enchant",
    "free",
    "limited",
    "range",
    "of",
    "towards",
    "inside",
    "sphere",
    "cube",
    "self",
    "other",
    "ball",
    "mental",
    "physical",
    "grow",
    "shrink",
    "demon",
    "elemental",
    "spirit",
    "animal",
    "creature",
    "beast",
    "humanoid",
    "undead",
    "fresh",
    "stale",
    "phnglui",
    "mglwnafh",
    "cthulhu",
    "rlyeh",
    "wgahnagl",
    "fhtagn",
    "baguette",
];

/// The sprites these screens draw.
#[derive(Debug, Clone)]
pub(in crate::hud) struct StationSprites {
    /// A beacon's button: plain, highlighted, selected, disabled; then Done and Cancel.
    beacon: [SpriteInfo; 4],
    confirm: SpriteInfo,
    cancel: SpriteInfo,
    fuel_length: SpriteInfo,
    brew_progress: SpriteInfo,
    bubbles: SpriteInfo,
    grindstone_error: SpriteInfo,
    /// An enchanting table's offer: plain, disabled, highlighted; then its level, enabled
    /// and disabled.
    offer: [SpriteInfo; 3],
    levels: [[SpriteInfo; 3]; 2],
    slot: SpriteInfo,
    chest_slots: SpriteInfo,
    /// Empty slots: brewing fuel, potion, lapis, saddle, horse armour, llama armour,
    /// nautilus armour.
    icons: [SpriteInfo; 7],
    /// A book's page buttons: forward, highlighted; backward, highlighted.
    pub(in crate::hud) pages: [SpriteInfo; 4],
    /// `Button`: plain, disabled, highlighted.
    pub(in crate::hud) button: [SpriteInfo; 3],
}

impl StationSprites {
    pub(in crate::hud) fn with(s: &impl Fn(&str) -> SpriteInfo) -> StationSprites {
        let c = |n: &str| s(&format!("container/{n}"));
        StationSprites {
            beacon: [
                "button",
                "button_highlighted",
                "button_selected",
                "button_disabled",
            ]
            .map(|n| c(&format!("beacon/{n}"))),
            confirm: c("beacon/confirm"),
            cancel: c("beacon/cancel"),
            fuel_length: c("brewing_stand/fuel_length"),
            brew_progress: c("brewing_stand/brew_progress"),
            bubbles: c("brewing_stand/bubbles"),
            grindstone_error: c("grindstone/error"),
            offer: ["", "_disabled", "_highlighted"]
                .map(|n| c(&format!("enchanting_table/enchantment_slot{n}"))),
            levels: ["", "_disabled"]
                .map(|d| [1, 2, 3].map(|l| c(&format!("enchanting_table/level_{l}{d}")))),
            slot: c("slot"),
            chest_slots: c("horse/chest_slots"),
            icons: [
                "brewing_fuel",
                "potion",
                "lapis_lazuli",
                "saddle",
                "horse_armor",
                "llama_armor",
                "nautilus_armor_inventory",
            ]
            .map(|n| c(&format!("slot/{n}"))),
            pages: [
                "page_forward",
                "page_forward_highlighted",
                "page_backward",
                "page_backward_highlighted",
            ]
            .map(|n| s(&format!("widget/{n}"))),
            button: ["button", "button_disabled", "button_highlighted"]
                .map(|n| s(&format!("widget/{n}"))),
        }
    }

    /// `Slot.getNoItemIcon` of this module's slots.
    pub(in crate::hud) fn icon(&self, rule: Rule, kind: Kind) -> Option<&SpriteInfo> {
        Some(match rule {
            Rule::BrewingFuel => &self.icons[0],
            Rule::Potion => &self.icons[1],
            Rule::Lapis => &self.icons[2],
            Rule::MountEquipment(EquipmentSlot::Saddle) => &self.icons[3],
            Rule::MountEquipment(_) => match kind {
                Kind::Mount(m) if m.nautilus => &self.icons[6],
                Kind::Mount(m) if m.llama => &self.icons[5],
                _ => &self.icons[4],
            },
            _ => return None,
        })
    }
}

fn translated(key: &str) -> Arc<Tag> {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    Arc::new(Tag::Compound(c))
}

/// `Component.translatable(key, args...)` in `colour` (a `ChatFormatting` name).
fn translated_with(key: &str, args: Vec<Tag>, colour: Option<&str>) -> Tag {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    if !args.is_empty() {
        c.put("with", Tag::List(args));
    }
    if let Some(colour) = colour {
        c.put("color", Tag::String(colour.into()));
    }
    Tag::Compound(c)
}

static PRIMARY: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("block.minecraft.beacon.primary"));
static SECONDARY: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated("block.minecraft.beacon.secondary"));
static DONE: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("gui.done"));
static CANCEL: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("gui.cancel"));
static TAKE_BOOK: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("lectern.take_book"));
/// Each effect's name by registry id, and with " II" (`BeaconUpgradePowerButton`).
static EFFECT_NAMES: LazyLock<Vec<[Arc<Tag>; 2]>> = LazyLock::new(|| {
    super::super::EFFECTS
        .iter()
        .map(|(name, ..)| {
            let key = format!("effect.minecraft.{name}");
            let mut two = Compound::new();
            two.put("translate", Tag::String(key.clone()));
            two.put("extra", Tag::List(vec![Tag::String(" II".into())]));
            [translated(&key), Arc::new(Tag::Compound(two))]
        })
        .collect()
});

/// `EnchantmentNames.getRandomName`: three or four of the words, as much of them as
/// `width` takes in the alt font (`headByWidth`).
pub fn random_name(random: &mut JavaRandom, font: &Font, width: i32) -> String {
    let n = random.next_int(2) + 3;
    let mut words = String::new();
    for i in 0..n {
        if i != 0 {
            words.push(' ');
        }
        words.push_str(WORDS[random.next_int(WORDS.len() as i32) as usize]);
    }
    let mut left = width as f32;
    let mut end = 0;
    for (i, c) in words.char_indices() {
        left -= font.glyph(c).advance(false);
        if left < 0.0 {
            break;
        }
        end = i + c.len_utf8();
    }
    words.truncate(end);
    words
}

impl HudLayout {
    /// A text line from `tag`'s first line.
    fn line(memory: &mut HudMemory, tag: &Arc<Tag>, font: &Font, lang: &dyn Lang) -> Arc<TextLine> {
        memory.lines(tag, Wrap::Single, font, lang)[0].clone()
    }

    /// What these screens draw over the window's picture, before the slots
    /// (`extractBackground` and the screens' buttons).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn station_background(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        memory: &mut HudMemory,
        lang: &dyn Lang,
        d: &ContainerDraw<'_>,
        stacks: &mut Vec<Stack>,
        (left, top): (i32, i32),
    ) {
        let s = &sprites.container.station;
        let t = sprites.texture;
        let v = d.view;
        match v.kind {
            Kind::BrewingStand => {
                let [ticks, fuel, total_ticks, total_fuel, ..] = v.data[..] else {
                    return;
                };
                let length = if total_fuel > 0 {
                    (-(-18 * fuel).div_euclid(total_fuel)).clamp(0, 18)
                } else {
                    0
                };
                if length > 0 {
                    let (x, y) = (left + 60, top + 44);
                    self.under.blit_part(
                        &s.fuel_length,
                        t,
                        [18, 4],
                        [0, 0],
                        x,
                        y,
                        length,
                        4,
                        WHITE,
                    );
                }
                if ticks > 0 && total_ticks > 0 {
                    let length = (28.0 * (1.0 - ticks as f32 / total_ticks as f32)) as i32;
                    if length > 0 {
                        let (x, y) = (left + 97, top + 16);
                        self.under.blit_part(
                            &s.brew_progress,
                            t,
                            [9, 28],
                            [0, 0],
                            x,
                            y,
                            9,
                            length,
                            WHITE,
                        );
                    }
                    let length = BUBBLES[(ticks / 2 % 7) as usize];
                    if length > 0 {
                        let (x, y) = (left + 63, top + 14 + 29 - length);
                        self.under.blit_part(
                            &s.bubbles,
                            t,
                            [12, 29],
                            [0, 29 - length],
                            x,
                            y,
                            12,
                            length,
                            WHITE,
                        );
                    }
                }
            }
            Kind::Grindstone => {
                let has = |i: usize| v.stacks.get(i).is_some_and(|s| !s.is_empty());
                if (has(0) || has(1)) && !has(2) {
                    self.under
                        .blit(&s.grindstone_error, t, left + 92, top + 31, 28, 21, WHITE);
                }
            }
            Kind::Mount(m) => {
                if m.columns > 0 && !m.nautilus {
                    let w = i32::from(m.columns) * 18;
                    self.under.blit_part(
                        &s.chest_slots,
                        t,
                        [90, 54],
                        [0, 0],
                        left + 79,
                        top + 17,
                        w,
                        54,
                        WHITE,
                    );
                }
                if m.saddle_shown {
                    self.under
                        .blit(&s.slot, t, left + 7, top + 17, 18, 18, WHITE);
                }
                if m.body_shown {
                    self.under
                        .blit(&s.slot, t, left + 7, top + 35, 18, 18, WHITE);
                }
            }
            Kind::Beacon => {
                if let Some(st) = &v.station {
                    let places = [20, 41, 63, 86, 108];
                    for (stack, x) in st.items.iter().zip(places) {
                        self.item(stacks, stack.clone(), left + x, top + 109, 0.0);
                    }
                    for b in st.buttons.iter().filter(|b| b.visible) {
                        let hovered = b.contains(f64::from(d.mouse.0), f64::from(d.mouse.1));
                        let ground = if !b.active {
                            &s.beacon[3]
                        } else if b.selected {
                            &s.beacon[2]
                        } else if hovered || b.focused {
                            &s.beacon[1]
                        } else {
                            &s.beacon[0]
                        };
                        self.under
                            .blit(ground, t, b.x, b.y, b.width, b.height, WHITE);
                        let icon = match b.kind {
                            ButtonKind::BeaconEffect { effect, .. } => usize::try_from(effect)
                                .ok()
                                .and_then(|e| sprites.effects.get(e)),
                            ButtonKind::BeaconConfirm => Some(&s.confirm),
                            _ => Some(&s.cancel),
                        };
                        if let Some(icon) = icon {
                            self.under.blit(icon, t, b.x + 2, b.y + 2, 18, 18, WHITE);
                        }
                    }
                }
            }
            Kind::Enchantment => {
                self.enchanting_offers(sprites, font, memory, lang, d, (left, top))
            }
            _ => {}
        }
    }

    /// `EnchantmentScreen.extractBackground`'s three offers.
    fn enchanting_offers(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        _memory: &mut HudMemory,
        _lang: &dyn Lang,
        d: &ContainerDraw<'_>,
        (left, top): (i32, i32),
    ) {
        let s = &sprites.container.station;
        let t = sprites.texture;
        let v = d.view;
        let Some(st) = &v.station else {
            return;
        };
        let seed = v.data.get(menus::ENCHANT_SEED).copied().unwrap_or(0);
        let mut random = JavaRandom::new(i64::from(seed));
        let lapis = v
            .stacks
            .get(1)
            .map_or(0, |s| if s.is_empty() { 0 } else { s.count });
        for i in 0..3 {
            let (x, y) = (left + 60, top + 14 + 19 * i as i32);
            let text_x = x + 20;
            let cost = v.data.get(menus::ENCHANT_COSTS + i).copied().unwrap_or(0);
            if cost == 0 {
                self.under.blit(&s.offer[1], t, x, y, 108, 19, WHITE);
                continue;
            }
            let cost_text = cost.to_string();
            let width = 86 - text_width(font, &cost_text);
            // (The words are drawn in the alt font: without it they take no room.)
            let words = d.alt_font.map(|alt| random_name(&mut random, alt, width));
            let mut colour: u32 = 0xFF68_5E4A;
            let cost_colour;
            if (lapis < i as i32 + 1 || st.experience_level < cost) && !st.infinite_materials {
                self.under.blit(&s.offer[1], t, x, y, 108, 19, WHITE);
                self.under
                    .blit(&s.levels[1][i], t, x + 1, y + 1, 16, 16, WHITE);
                colour = 0xFF00_0000 | (colour & 0x00FE_FEFE) >> 1;
                cost_colour = 0xFF40_7F10;
            } else {
                let (mx, my) = (d.mouse.0 - x, d.mouse.1 - y);
                if (0..108).contains(&mx) && (0..19).contains(&my) {
                    self.under.blit(&s.offer[2], t, x, y, 108, 19, WHITE);
                    colour = 0xFFFF_FF80;
                } else {
                    self.under.blit(&s.offer[0], t, x, y, 108, 19, WHITE);
                }
                self.under
                    .blit(&s.levels[0][i], t, x + 1, y + 1, 16, 16, WHITE);
                cost_colour = 0xFF80_FF20;
            }
            if let (Some(words), Some(alt)) = (words, d.alt_font) {
                self.alt_text(&words, alt, text_x, y + 2, colour);
            }
            let cost_x = text_x + 86 - text_width(font, &cost_text);
            self.text(
                format_args!("{cost_text}"),
                cost_x,
                y + 2 + 7,
                cost_colour,
                true,
            );
        }
    }

    /// A line in the alt font, without a shadow (`textWithWordWrap` of one line).
    fn alt_text(&mut self, words: &str, alt: &Font, x: i32, y: i32, colour: u32) {
        let chars: Vec<(char, Style)> = words.chars().map(|c| (c, Style::default())).collect();
        let width: f32 = chars
            .iter()
            .map(|(c, _)| alt.glyph(*c).advance(false))
            .sum();
        let line = Arc::new(TextLine {
            chars,
            width: width.ceil() as i32,
            actives: Arc::default(),
        });
        self.styled(&line, [0, 0], 1, x, y, colour, false);
        self.mark_alt();
    }

    /// The beacon's labels (`BeaconScreen.extractLabels`), which take the place of the
    /// title and the inventory's. Whether the screen has labels of its own.
    pub(super) fn station_labels(
        &mut self,
        font: &Font,
        memory: &mut HudMemory,
        lang: &dyn Lang,
        kind: Kind,
        (left, top): (i32, i32),
    ) -> bool {
        if kind != Kind::Beacon {
            return false;
        }
        for (label, x) in [(&*PRIMARY, 62), (&*SECONDARY, 169)] {
            let line = Self::line(memory, label, font, lang);
            self.styled(
                &line,
                [0, 0],
                1,
                left + x - line.width / 2,
                top + 10,
                BEACON_LABEL,
                true,
            );
        }
        true
    }

    /// A tooltip of these screens under the pointer: a beacon's button's
    /// (`WidgetTooltipHolder`, `MenuTooltipPositioner`), drawn before a slot's would
    /// be; an enchanting table's offer's (`EnchantmentScreen.extractRenderState`).
    /// Whether one was drawn.
    pub(super) fn station_tooltip(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        memory: &mut HudMemory,
        lang: &dyn Lang,
        d: &ContainerDraw<'_>,
        (left, top): (i32, i32),
    ) -> bool {
        let v = d.view;
        let Some(st) = &v.station else {
            return false;
        };
        let (mx, my) = d.mouse;
        match v.kind {
            Kind::Beacon => {
                let Some(b) = st
                    .buttons
                    .iter()
                    .find(|b| b.visible && b.contains(f64::from(mx), f64::from(my)))
                else {
                    return false;
                };
                let tag = match b.kind {
                    ButtonKind::BeaconEffect {
                        effect, upgrade, ..
                    } => {
                        match usize::try_from(effect)
                            .ok()
                            .and_then(|e| EFFECT_NAMES.get(e))
                        {
                            Some(names) => names[usize::from(upgrade)].clone(),
                            None => return false,
                        }
                    }
                    ButtonKind::BeaconConfirm => DONE.clone(),
                    _ => CANCEL.clone(),
                };
                let lines = memory.lines(&tag, Wrap::Split(170), font, lang);
                let (w, h) = tooltip_size(&lines);
                let at = menu_tooltip_place(d, b, (w, h));
                self.tooltip_lines(sprites, &lines, at);
                true
            }
            Kind::Enchantment => {
                for (i, clue) in st.clues.iter().enumerate() {
                    let Some(clue) = clue else {
                        continue;
                    };
                    let cost = v.data.get(menus::ENCHANT_COSTS + i).copied().unwrap_or(0);
                    let (x, y) = (mx - left, my - top);
                    // `isHovering(60, 14 + 19 * i, 108, 17)`: a unit more around.
                    let top_edge = 13 + 19 * i as i32;
                    let over = (59..169).contains(&x) && (top_edge..top_edge + 19).contains(&y);
                    if !over || cost <= 0 || clue.level < 0 {
                        continue;
                    }
                    let tags = offer_tooltip(clue, i as i32 + 1, cost, st, v.stacks.get(1));
                    let lines: Vec<Arc<TextLine>> = tags
                        .iter()
                        .map(|t| memory.lines(t, Wrap::Single, font, lang)[0].clone())
                        .collect();
                    let (w, h) = tooltip_size(&lines);
                    let at = default_tooltip_place(d, (w, h));
                    self.tooltip_lines(sprites, &lines, at);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// `GuiGraphicsExtractor.tooltip` of these lines at `(x, y)` (no gap after the
    /// first line).
    pub(in crate::hud) fn tooltip_lines(
        &mut self,
        sprites: &HudSprites,
        lines: &[Arc<TextLine>],
        (x, y): (i32, i32),
    ) {
        let s = &sprites.container;
        let (w, h) = tooltip_size(lines);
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
        for (i, line) in lines.iter().enumerate() {
            self.styled(line, [0, 0], 1, x, y + 10 * i as i32, WHITE, true);
        }
    }

    /// The lectern's book screen (`BookViewScreen.extractBackground`,
    /// `extractRenderState`), sharing book rendering with [`crate::hud::book`].
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lectern(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        d: &ContainerDraw<'_>,
    ) {
        let (left, top) = (
            super::super::book::book_left(d.width),
            super::super::book::BOOK_TOP,
        );
        self.book_picture(d.background, left, top);
        let Some(st) = &d.view.station else {
            return;
        };
        let (mx, my) = (f64::from(d.mouse.0), f64::from(d.mouse.1));
        for b in st.buttons.iter().filter(|b| b.visible) {
            let hovered = b.contains(mx, my);
            match b.kind {
                ButtonKind::PageForward | ButtonKind::PageBack => {
                    self.book_page_button(
                        sprites,
                        b.kind == ButtonKind::PageForward,
                        b.x,
                        b.y,
                        hovered,
                    );
                }
                ButtonKind::Done | ButtonKind::TakeBook => {
                    let label = if b.kind == ButtonKind::Done {
                        &*DONE
                    } else {
                        &*TAKE_BOOK
                    };
                    self.book_button(
                        sprites,
                        font,
                        lang,
                        memory,
                        [b.x, b.y, b.width, b.height],
                        label,
                        b.active,
                        hovered || b.focused,
                    );
                }
                _ => {}
            }
        }
        // `getPageNumberMessage`, right-aligned; then the page's lines.
        let page_idx = usize::try_from(st.page).unwrap_or(0);
        self.book_page_indicator(font, lang, memory, left, top, page_idx, st.pages.len());
        let Some(page) = usize::try_from(st.page).ok().and_then(|p| st.pages.get(p)) else {
            return;
        };
        self.book_page_lines(font, lang, memory, left, top, page, None);
    }
}

/// A tooltip's size: its widest line, and ten units a line less two.
fn tooltip_size(lines: &[Arc<TextLine>]) -> (i32, i32) {
    let w = lines.iter().map(|l| l.width).max().unwrap_or(0);
    (w, lines.len() as i32 * 10 - 2)
}

/// `DefaultTooltipPositioner`.
fn default_tooltip_place(d: &ContainerDraw<'_>, (w, h): (i32, i32)) -> (i32, i32) {
    let (mut x, mut y) = (d.mouse.0 + 12, d.mouse.1 - 12);
    if x + w > d.width {
        x = (x - 24 - w).max(4);
    }
    if y + h + 3 > d.height {
        y = d.height - (h + 3);
    }
    (x, y)
}

/// `MenuTooltipPositioner` beside a widget.
fn menu_tooltip_place(d: &ContainerDraw<'_>, b: &Button, (w, h): (i32, i32)) -> (i32, i32) {
    let (mx, my) = d.mouse;
    let offset = |mouse: i32, widget: i32, height: i32| {
        let distance = (mouse - widget).abs().min(height);
        let f = distance as f32 / height as f32;
        (height as f32 - 3.0 + f * (5.0 - (height as f32 - 3.0))).round() as i32
    };
    let mut x = mx + 12;
    if x + w > d.width - 5 {
        x = (mx - 12 - w).max(9);
    }
    let mut y = my + 3;
    let padded = h + 3 + 3;
    let lowest = b.y + b.height + 3 + offset(0, 0, b.height);
    if lowest + padded <= d.height - 5 {
        y += offset(y, b.y, b.height);
    } else {
        y -= padded + offset(y, b.y + b.height, b.height);
    }
    (x, y)
}

/// An enchanting table's offer's tooltip: what it gives (`container.enchant.clue`
/// with `Enchantment.getFullname`), then what it costs unless materials are infinite.
fn offer_tooltip(
    clue: &ruthenium_sim::session::EnchantClue,
    lapis_cost: i32,
    level_cost: i32,
    st: &StationView,
    lapis: Option<&Stack>,
) -> Vec<Arc<Tag>> {
    // `getFullname`: the name in red for a curse, else grey, where it has no colour of
    // its own, and the level unless there is only one.
    let mut name = match clue.name.as_deref() {
        Some(Tag::Compound(c)) => c.clone(),
        Some(Tag::String(s)) => {
            let mut c = Compound::new();
            c.put("text", Tag::String(s.clone()));
            c
        }
        _ => {
            let mut c = Compound::new();
            c.put("text", Tag::String(String::new()));
            c
        }
    };
    if name.get("color").is_none() {
        name.put(
            "color",
            Tag::String(if clue.curse { "red" } else { "gray" }.into()),
        );
    }
    if clue.level != 1 || clue.max_level != 1 {
        let mut extra = name.list("extra").to_vec();
        extra.push(Tag::String(" ".into()));
        extra.push(translated_with(
            &format!("enchantment.level.{}", clue.level),
            Vec::new(),
            None,
        ));
        name.put("extra", Tag::List(extra));
    }
    let mut lines = vec![Arc::new(translated_with(
        "container.enchant.clue",
        vec![Tag::Compound(name)],
        Some("white"),
    ))];
    if st.infinite_materials {
        return lines;
    }
    lines.push(Arc::new(Tag::String(String::new())));
    if st.experience_level < level_cost {
        lines.push(Arc::new(translated_with(
            "container.enchant.level.requirement",
            vec![Tag::String(level_cost.to_string())],
            Some("red"),
        )));
        return lines;
    }
    let lapis = lapis.map_or(0, |s| if s.is_empty() { 0 } else { s.count });
    let (lapis_key, level_key, args) = if lapis_cost == 1 {
        (
            "container.enchant.lapis.one",
            "container.enchant.level.one",
            Vec::new(),
        )
    } else {
        (
            "container.enchant.lapis.many",
            "container.enchant.level.many",
            vec![Tag::String(lapis_cost.to_string())],
        )
    };
    let colour = if lapis >= lapis_cost { "gray" } else { "red" };
    lines.push(Arc::new(translated_with(
        lapis_key,
        args.clone(),
        Some(colour),
    )));
    lines.push(Arc::new(translated_with(level_key, args, Some("gray"))));
    lines
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use ruthenium_assets::font::Glyph;
    use ruthenium_assets::meta::GuiScaling;
    use ruthenium_sim::menu::mount::{Mount, MountState};
    use ruthenium_sim::menu::{Kind, Menu};
    use ruthenium_sim::session::{Button, ButtonKind, ContainerView, StationView};

    use super::*;
    use crate::draw::DrawList;

    /// Sprites told apart by their coordinates, as the HUD's tests do.
    struct Names(RefCell<Vec<String>>);

    impl Names {
        fn sprites(&self) -> HudSprites {
            HudSprites::with(7, |id| {
                let mut names = self.0.borrow_mut();
                names.push(id.path().to_owned());
                let n = (names.len() - 1) as f32;
                SpriteInfo {
                    uv: [n, 0.0, n + 1.0, 1.0],
                    width: 16,
                    height: 16,
                    scaling: GuiScaling::Stretch,
                }
            })
        }

        /// The colour each quad of a sprite named `name` is drawn in.
        fn colours(&self, list: &DrawList, name: &str) -> Vec<u32> {
            let names = self.0.borrow();
            list.quads()
                .iter()
                .filter(|q| q.texture == 7 && names[q.uv[0].floor() as usize] == name)
                .map(|q| q.color)
                .collect()
        }

        /// Each quad of a sprite named `name`: left, top, width, height.
        fn of(&self, list: &DrawList, name: &str) -> Vec<[i32; 4]> {
            let names = self.0.borrow();
            list.quads()
                .iter()
                .filter(|q| q.texture == 7 && names[q.uv[0].floor() as usize] == name)
                .map(|q| {
                    let [x0, y0, x1, y1] = q.rect.map(|v| v as i32);
                    [x0, y0, x1 - x0, y1 - y0]
                })
                .collect()
        }
    }

    /// Every character six wide, a space four.
    fn font() -> Font {
        let glyph = |advance| Glyph {
            advance,
            ..Glyph::MISSING
        };
        Font::of_glyphs((' '..='~').map(|c| (c, glyph(if c == ' ' { 4.0 } else { 6.0 }))))
    }

    fn view(kind: Kind, data: Vec<i32>, station: Option<StationView>) -> ContainerView {
        let menu = Menu::new(kind, 1);
        let (image_width, image_height) = ruthenium_sim::menu::screen::image_size(kind);
        ContainerView {
            serial: 1,
            kind,
            title: Some(Arc::new(Tag::String("Title".into()))),
            image_width,
            image_height,
            slots: menu.slots.iter().map(|s| (s.x, s.y, s.rule)).collect(),
            stacks: vec![Stack::empty(); menu.slots.len()],
            carried: Stack::empty(),
            tooltip: None,
            recipe_book: None,
            screen: ruthenium_sim::menu::screen::View {
                left: 0,
                top: 0,
                hovered: None,
                quick_craft: None,
            },
            data,
            cooldowns: vec![Default::default(); menu.slots.len()],
            creative: None,
            station,
            work: None,
        }
    }

    /// Lays out `v` on a 400 by 300 GUI with the pointer at `mouse`; the window's
    /// corner.
    fn draw(names: &Names, v: &ContainerView, mouse: (i32, i32)) -> (HudLayout, (i32, i32)) {
        let (layout, _, corner) = draw_layers(names, v, mouse);
        (layout, corner)
    }

    /// As [`draw`], with what is laid out over it: the stack on the cursor and the
    /// tooltips.
    fn draw_layers(
        names: &Names,
        v: &ContainerView,
        mouse: (i32, i32),
    ) -> (HudLayout, HudLayout, (i32, i32)) {
        draw_preview(names, v, mouse, None)
    }

    /// As [`draw_layers`], with Container Preview's `preview`; the stacks the
    /// window's and the front's items show, one after the other.
    fn draw_preview(
        names: &Names,
        v: &ContainerView,
        mouse: (i32, i32),
        preview: Option<crate::hud::ContainerPreviewStyle>,
    ) -> (HudLayout, HudLayout, (i32, i32)) {
        let sprites = names.sprites();
        let (font, alt) = (font(), font());
        let mut layout = HudLayout::default();
        let mut front = HudLayout::default();
        let d = ContainerDraw {
            view: v,
            width: 400,
            height: 300,
            mouse,
            background: Some(3),
            recipe_book_background: None,
            partial: 0.0,
            alt_font: Some(&alt),
            preview,
            map_pictures: None,
            gui_banner_pictures: None,
        };
        layout.container(
            &sprites,
            &font,
            &(),
            &mut HudMemory::default(),
            &d,
            &mut Vec::new(),
            &mut front,
        );
        (
            layout,
            front,
            ((400 - v.image_width) / 2, (300 - v.image_height) / 2),
        )
    }

    /// The texts laid out: what, where, colour and whether in the alt font.
    fn texts(l: &HudLayout) -> Vec<(String, i32, i32, u32, bool)> {
        l.texts[..l.texts_used]
            .iter()
            .map(|t| {
                let s = match &t.line {
                    Some(line) => line.chars.iter().map(|(c, _)| *c).collect(),
                    None => t.text.clone(),
                };
                (s, t.x as i32, t.y as i32, t.color, t.alt)
            })
            .collect()
    }

    /// `AbstractContainerScreen.extractContents`: the labels before the slots. A
    /// server's title can be a picture over the whole window (a glyph of its pack's
    /// font), and the items show over it.
    #[test]
    fn a_windows_labels_lie_under_its_items_and_their_counts_over_them() {
        let names = Names(RefCell::new(Vec::new()));
        let mut v = view(Kind::Chest(3), Vec::new(), None);
        v.stacks[0] = Stack {
            identity: 1,
            item: 1,
            count: 5,
            ..Stack::empty()
        };
        let corner = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
        let mouse = (corner.0 + v.slots[0].0 + 1, corner.1 + v.slots[0].1 + 1);
        let (layout, _) = draw(&names, &v, mouse);
        let placed = |what: &str| {
            let t = layout.texts[..layout.texts_used]
                .iter()
                .find(|t| match &t.line {
                    Some(line) => line.chars.iter().map(|(c, _)| *c).eq(what.chars()),
                    None => t.text == what,
                })
                .unwrap_or_else(|| panic!("no {what}"));
            (t.under, t.at)
        };
        // The title and the inventory's name: under the items, over the window's
        // picture and under the hovered slot's highlight, which comes after them.
        let back = names.of(&layout.under, "container/slot_highlight_back");
        assert_eq!(back.len(), 1);
        let under = layout.under.quads().len();
        assert_eq!(placed("Title"), (true, under - 1));
        // (No language here: the name is its key.)
        assert_eq!(placed("container.inventory"), (true, under - 1));
        assert_eq!(layout.items.len(), 1);
        // The stack's count: over the items.
        assert!(!placed("5").0);
    }

    #[test]
    fn a_bundles_tooltip_shows_over_a_carried_stack() {
        use ruthenium_sim::session::ItemTooltip;
        use ruthenium_sim::tooltip::bundle::{Bundle, Fraction};
        let names = Names(RefCell::new(Vec::new()));
        let held = Stack {
            identity: 1,
            item: 1,
            count: 1,
            ..Stack::empty()
        };
        let mut v = view(Kind::Inventory, Vec::new(), None);
        v.stacks[9] = held.clone();
        v.carried = held;
        let tooltip = |bundle: Option<Bundle>| {
            Some(Arc::new(ItemTooltip {
                slot: 9,
                lines: vec![Arc::new(Tag::String("Bundle".into()))],
                bundle: bundle.map(Arc::new),
                ..Default::default()
            }))
        };
        let corner = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
        let mouse = (corner.0 + v.slots[9].0 + 1, corner.1 + v.slots[9].1 + 1);
        let named = |front: &HudLayout| texts(front).iter().any(|t| t.0 == "Bundle");
        // Another item's tooltip waits until nothing is carried.
        v.tooltip = tooltip(None);
        let (_, front, _) = draw_layers(&names, &v, mouse);
        assert!(!named(&front));
        // A bundle's shows, its picture with it (`showTooltipWithItemInHand`).
        v.tooltip = tooltip(Some(Bundle {
            items: vec![v.stacks[9].clone()],
            selected: -1,
            weight: Some(Fraction {
                numerator: 1,
                denominator: 2,
            }),
            selected_name: None,
            selected_style: None,
        }));
        let (_, front, _) = draw_layers(&names, &v, mouse);
        assert!(named(&front));
        let bar = "container/bundle/bundle_progressbar_border";
        assert_eq!(names.of(&front.over, bar).len(), 1);
    }

    #[test]
    fn container_preview_tints_a_dyed_box_and_merges_stacks_when_asked() {
        use crate::hud::ContainerPreviewStyle;
        use ruthenium_sim::session::ItemTooltip;
        let names = Names(RefCell::new(Vec::new()));
        let held = |count| Stack {
            identity: 1,
            item: 1,
            count,
            ..Stack::empty()
        };
        let mut slots = vec![Stack::empty(); 27];
        (slots[0], slots[4], slots[26]) = (held(64), held(1), held(7));
        // Merged: 1728 of one, 5 of another, the rest of the row empty.
        let mut merged = vec![Stack::empty(); 9];
        (merged[0], merged[1]) = (held(1728), held(5));
        let line = |s: &str| Arc::new(Tag::String(s.into()));
        let contents = ruthenium_sim::tooltip::Contents {
            slots,
            columns: 9,
            lines: 1..2,
            dye: Some(0xB02E26),
            merged,
            ..Default::default()
        };
        let mut v = view(Kind::Inventory, Vec::new(), None);
        v.stacks[9] = held(1);
        let with = |contents: &ruthenium_sim::tooltip::Contents| {
            Some(Arc::new(ItemTooltip {
                slot: 9,
                lines: vec![line("Box"), line("stacks"), line("Lore")],
                contents: Some(Arc::new(contents.clone())),
                ..Default::default()
            }))
        };
        v.tooltip = with(&contents);
        let corner = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
        let mouse = (corner.0 + v.slots[9].0 + 1, corner.1 + v.slots[9].1 + 1);
        let (x, y) = (mouse.0 + 12, mouse.1 - 12);
        let said = |l: &HudLayout| -> Vec<(String, i32, i32)> {
            texts(l).into_iter().map(|t| (t.0, t.1, t.2)).collect()
        };
        let slot = "container/slot";
        // Plain: every slot as the sprite is.
        let plain = ContainerPreviewStyle::default();
        let (_, front, _) = draw_preview(&names, &v, mouse, Some(plain));
        assert_eq!(names.colours(&front.under, slot), [WHITE; 27]);
        // Tinted: the red dye halfway to white, (255 + 0xB0) / 2 and so on, rounded up.
        let tinted = ContainerPreviewStyle {
            tint: true,
            ..plain
        };
        let (_, front, _) = draw_preview(&names, &v, mouse, Some(tinted));
        assert_eq!(names.colours(&front.under, slot), [0xFFD8_9793; 27]);
        // A box with no dye: as it is.
        let undyed = ruthenium_sim::tooltip::Contents {
            dye: None,
            ..contents.clone()
        };
        v.tooltip = with(&undyed);
        let (_, front, _) = draw_preview(&names, &v, mouse, Some(tinted));
        assert_eq!(names.colours(&front.under, slot), [WHITE; 27]);
        // Compact: the merged stacks' one row, the lines after it nearer; a count that
        // would not fit written short where the game writes counts.
        v.tooltip = with(&contents);
        let compact = ContainerPreviewStyle {
            compact: true,
            ..plain
        };
        let (_, front, _) = draw_preview(&names, &v, mouse, Some(compact));
        let drawn = names.of(&front.under, slot);
        assert_eq!(drawn.len(), 9);
        assert_eq!(drawn[8], [x + 8 * 18, y + 12, 18, 18]);
        let items: Vec<(i32, i32)> = front.items.iter().map(|i| (i.x, i.y)).collect();
        assert_eq!(items, [(x + 1, y + 13), (x + 18 + 1, y + 13)]);
        let lines = said(&front);
        assert!(
            lines.contains(&("Lore".into(), x, y + 12 + 20)),
            "{lines:?}"
        );
        // "1.7k", four characters six wide (24 > 18): scaled to 18/24 = 0.75 so it
        // begins at the slot's left edge x and meets its right and bottom edges.
        let short = front
            .texts()
            .iter()
            .find(|t| t.text == "1.7k")
            .expect("1.7k drawn");
        assert_eq!(short.x, x as f32);
        assert_eq!(short.scale, 18.0 / 24.0);
        assert_eq!(short.y, (y + 12 + 18) as f32 - 8.0 * short.scale);
        assert!(!lines.iter().any(|l| l.0 == "1728"), "{lines:?}");
        assert!(lines.contains(&("5".into(), x + 18 + 1 + 19 - 2 - 6, y + 13 + 9)));
        // Past six rows of kinds: the merged line that counts them right under.
        let crowded = ruthenium_sim::tooltip::Contents {
            more: Some(line("and 2 more")),
            merged_more: Some(line("and 1 more")),
            ..contents.clone()
        };
        v.tooltip = with(&crowded);
        let (_, front, _) = draw_preview(&names, &v, mouse, Some(compact));
        let lines = said(&front);
        assert!(
            lines.contains(&("and 1 more".into(), x, y + 32)),
            "{lines:?}"
        );
        assert!(!lines.iter().any(|l| l.0 == "and 2 more"), "{lines:?}");
        let (_, front, _) = draw_preview(&names, &v, mouse, Some(plain));
        let lines = said(&front);
        assert!(
            lines.contains(&("and 2 more".into(), x, y + 68)),
            "{lines:?}"
        );
    }

    #[test]
    fn container_preview_counts_stay_inside_their_slots() {
        use crate::hud::ContainerPreviewStyle;
        use ruthenium_sim::session::ItemTooltip;
        let vanilla_font = Font::of_glyphs((' '..='~').map(|c| {
            let advance = match c {
                '.' => 2.0,
                ' ' => 4.0,
                'k' => 5.0,
                _ => 6.0,
            };
            (
                c,
                Glyph {
                    advance,
                    ..Glyph::MISSING
                },
            )
        }));
        let held = |count| Stack {
            identity: 1,
            item: 1,
            count,
            ..Stack::empty()
        };
        // 1-digit, 2-digit, 3-digit, 3-char short, and 4-char short forms (k, m, b).
        let cases: [(i32, &str, bool); 9] = [
            (5, "5", true),
            (64, "64", true),
            (999, "999", true),
            (1_728, "1.7k", false),
            (9_999, "9.9k", false),
            (10_000, "10k", false),
            (125_000, "125k", false),
            (1_250_000, "1.2m", false),
            (i32::MAX, "2.1b", false),
        ];
        let merged: Vec<Stack> = cases.iter().map(|&(n, ..)| held(n)).collect();
        let line = |s: &str| Arc::new(Tag::String(s.into()));
        let mut v = view(Kind::Inventory, Vec::new(), None);
        v.stacks[9] = held(1);
        v.tooltip = Some(Arc::new(ItemTooltip {
            slot: 9,
            lines: vec![line("Box"), line("stacks")],
            contents: Some(Arc::new(ruthenium_sim::tooltip::Contents {
                slots: merged.clone(),
                columns: 9,
                lines: 1..2,
                merged,
                ..Default::default()
            })),
            ..Default::default()
        }));
        let corner = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
        let mouse = (corner.0 + v.slots[9].0 + 1, corner.1 + v.slots[9].1 + 1);
        let (x, y) = (mouse.0 + 12, mouse.1 - 12);
        let style = ContainerPreviewStyle {
            compact: true,
            ..ContainerPreviewStyle::default()
        };
        for (label, f) in [("vanilla", &vanilla_font), ("uniform", &font())] {
            let names = Names(RefCell::new(Vec::new()));
            let sprites = names.sprites();
            let (mut layout, mut front) = (HudLayout::default(), HudLayout::default());
            let d = ContainerDraw {
                view: &v,
                width: 400,
                height: 300,
                mouse,
                background: Some(3),
                recipe_book_background: None,
                partial: 0.0,
                alt_font: None,
                preview: Some(style),
                map_pictures: None,
                gui_banner_pictures: None,
            };
            layout.container(
                &sprites,
                f,
                &(),
                &mut HudMemory::default(),
                &d,
                &mut Vec::new(),
                &mut front,
            );
            for (col, &(_, want, vanilla_count)) in cases.iter().enumerate() {
                let sx = x + col as i32 * 18;
                let sy = y + 12;
                let t = front
                    .texts()
                    .iter()
                    .find(|t| t.text == want)
                    .unwrap_or_else(|| panic!("{label}: missing {want:?}"));
                let width = text_width(f, want);
                // Never overflows past the slot's left edge.
                assert!(t.x >= sx as f32, "{label} {want}: x={} < sx={sx}", t.x);
                // Right edge aligns with the slot's right edge (sx + 18).
                let right = t.x + width as f32 * t.scale;
                assert!(
                    (right - (sx + 18) as f32).abs() < 1e-4,
                    "{label} {want}: right={right}, want {}",
                    sx + 18
                );
                // Bottom of the 8-unit glyphs aligns with the slot's bottom edge (sy + 18).
                assert!(t.y >= sy as f32, "{label} {want}: y={} < sy={sy}", t.y);
                let bottom = t.y + 8.0 * t.scale;
                assert!(
                    (bottom - (sy + 18) as f32).abs() < 1e-4,
                    "{label} {want}: bottom={bottom}, want {}",
                    sy + 18
                );
                if vanilla_count || width <= 18 {
                    // 1-3 digit counts and short counts that already fit stay at unit scale,
                    // in vanilla's exact integer position.
                    assert_eq!(t.scale, 1.0, "{label} {want}");
                    assert_eq!(t.x, (sx + 1 + 19 - 2 - width) as f32, "{label} {want}");
                    assert_eq!(t.y, (sy + 1 + 6 + 3) as f32, "{label} {want}");
                } else {
                    // Wider short counts (e.g. "1.7k" = 19 in vanilla font) scale down to fit.
                    assert!(t.scale < 1.0 && t.scale > 0.0, "{label} {want}");
                    assert_eq!(t.x, sx as f32, "{label} {want}");
                }
            }
        }
    }

    #[test]
    fn container_preview_draws_a_containers_slots_in_its_tooltip() {
        use crate::hud::ContainerPreviewStyle;
        use ruthenium_sim::session::ItemTooltip;
        let names = Names(RefCell::new(Vec::new()));
        let held = |count| Stack {
            identity: 1,
            item: 1,
            count,
            ..Stack::empty()
        };
        // A shulker box in the first slot, three of its 27 slots full.
        let mut slots = vec![Stack::empty(); 27];
        (slots[0], slots[4], slots[26]) = (held(64), held(1), held(7));
        let line = |s: &str| Arc::new(Tag::String(s.into()));
        let mut v = view(Kind::Inventory, Vec::new(), None);
        v.stacks[9] = held(1);
        v.tooltip = Some(Arc::new(ItemTooltip {
            slot: 9,
            lines: vec![
                line("Box"),
                line("64 x Stone"),
                line("1 x Stick"),
                line("7 x Dirt"),
                line("Lore"),
            ],
            style: None,
            contents: Some(Arc::new(ruthenium_sim::tooltip::Contents {
                slots,
                columns: 9,
                lines: 1..4,
                ..Default::default()
            })),
            ..Default::default()
        }));
        // The pointer on that slot.
        let corner = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
        let mouse = (corner.0 + v.slots[9].0 + 1, corner.1 + v.slots[9].1 + 1);
        let said = |l: &HudLayout| -> Vec<(String, i32, i32)> {
            texts(l).into_iter().map(|t| (t.0, t.1, t.2)).collect()
        };
        // Off: the game's tooltip, its ground over the window's items.
        let (_, front, _) = draw_preview(&names, &v, mouse, None);
        assert!(names.of(&front.under, "container/slot").is_empty());
        assert_eq!(names.of(&front.over, "tooltip/background").len(), 1);
        assert_eq!(said(&front).len(), 5);
        // On: the name, the slots under it (its gap, then 18 a row), then the rest.
        let on = ContainerPreviewStyle::default();
        let (_, front, _) = draw_preview(&names, &v, mouse, Some(on));
        let (x, y) = (mouse.0 + 12, mouse.1 - 12);
        // 162 wide; 10 + 3 rows and 2 + 10 high: 12 around it.
        assert_eq!(
            names.of(&front.under, "tooltip/background"),
            [[x - 12, y - 12, 162 + 24, 76 + 24]]
        );
        assert!(names.of(&front.over, "tooltip/background").is_empty());
        let drawn = names.of(&front.under, "container/slot");
        assert_eq!(drawn.len(), 27);
        assert_eq!(drawn[0], [x, y + 12, 18, 18]);
        assert_eq!(drawn[10], [x + 18, y + 12 + 18, 18, 18]);
        assert_eq!(drawn[26], [x + 8 * 18, y + 12 + 36, 18, 18]);
        // The held stacks over them, each a unit in; their counts over those.
        let items: Vec<(i32, i32)> = front.items.iter().map(|i| (i.x, i.y)).collect();
        assert_eq!(
            items,
            [
                (x + 1, y + 13),
                (x + 4 * 18 + 1, y + 13),
                (x + 8 * 18 + 1, y + 13 + 36)
            ]
        );
        let lines = said(&front);
        assert_eq!(lines[0], ("Box".into(), x, y));
        assert!(lines.contains(&("Lore".into(), x, y + 68)), "{lines:?}");
        assert!(
            lines.contains(&("64".into(), x + 1 + 19 - 2 - 12, y + 13 + 9)),
            "{lines:?}"
        );
        assert!(!lines.iter().any(|l| l.0.contains(" x ")), "{lines:?}");
        // With the game's list kept: under the slots, before the rest.
        let kept = ContainerPreviewStyle { lines: true, ..on };
        let (_, front, _) = draw_preview(&names, &v, mouse, Some(kept));
        let lines = said(&front);
        assert!(
            lines.contains(&("64 x Stone".into(), x, y + 68)),
            "{lines:?}"
        );
        assert!(lines.contains(&("Lore".into(), x, y + 98)), "{lines:?}");
        // Past six rows: the line that counts the rest right under the slots.
        let mut tooltip = (**v.tooltip.as_ref().unwrap()).clone();
        let mut contents = (**tooltip.contents.as_ref().unwrap()).clone();
        contents.more = Some(line("and 2 more"));
        tooltip.contents = Some(Arc::new(contents));
        v.tooltip = Some(Arc::new(tooltip));
        let (_, front, _) = draw_preview(&names, &v, mouse, Some(on));
        let lines = said(&front);
        assert!(
            lines.contains(&("and 2 more".into(), x, y + 68)),
            "{lines:?}"
        );
        assert!(lines.contains(&("Lore".into(), x, y + 78)), "{lines:?}");
    }

    #[test]
    fn a_brewing_stand_shows_its_fuel_and_its_progress() {
        let names = Names(RefCell::new(Vec::new()));
        // 100 of 400 ticks left, 7 of 20 fuel: 6.3 of 18, drawn as 7.
        let v = view(Kind::BrewingStand, vec![100, 7, 400, 20], None);
        let (l, (x, y)) = draw(&names, &v, (0, 0));
        let under = &l.under;
        assert_eq!(
            names.of(under, "container/brewing_stand/fuel_length"),
            [[x + 60, y + 44, 7, 4]]
        );
        assert_eq!(
            names.of(under, "container/brewing_stand/brew_progress"),
            [[x + 97, y + 16, 9, 21]]
        );
        // Ticks 100: the second bubble picture, 24 high.
        assert_eq!(
            names.of(under, "container/brewing_stand/bubbles"),
            [[x + 63, y + 19, 12, 24]]
        );
        // Empty: the potions' and the fuel's icons; the title in the middle.
        assert_eq!(names.of(under, "container/slot/potion").len(), 3);
        assert_eq!(
            names.of(under, "container/slot/brewing_fuel"),
            [[x + 17, y + 17, 16, 16]]
        );
        let t = texts(&l);
        assert_eq!((t[0].0.as_str(), t[0].1), ("Title", x + (176 - 30) / 2));
        // Not brewing: no arrow and no bubbles.
        let v = view(Kind::BrewingStand, vec![0, 0, 0, 0], None);
        let (l, _) = draw(&names, &v, (0, 0));
        assert!(
            names
                .of(&l.under, "container/brewing_stand/bubbles")
                .is_empty()
        );
        assert!(
            names
                .of(&l.under, "container/brewing_stand/fuel_length")
                .is_empty()
        );
    }

    #[test]
    fn a_mounts_window_shows_its_chest_and_what_it_may_wear() {
        let names = Names(RefCell::new(Vec::new()));
        let state = MountState {
            alive: true,
            baby: false,
            tamed: true,
        };
        let llama = Mount::new("minecraft:llama", 79, 3, state, &Default::default()).unwrap();
        let mut v = view(Kind::Mount(llama), Vec::new(), None);
        // The saddle slot isn't there for a llama.
        v.slots[0].0 = ruthenium_sim::menu::HIDDEN;
        let (l, (x, y)) = draw(&names, &v, (0, 0));
        assert_eq!(
            names.of(&l.under, "container/horse/chest_slots"),
            [[x + 79, y + 17, 54, 54]]
        );
        assert_eq!(
            names.of(&l.under, "container/slot"),
            [[x + 7, y + 35, 18, 18]]
        );
        assert_eq!(
            names.of(&l.under, "container/slot/llama_armor"),
            [[x + 8, y + 36, 16, 16]]
        );
        assert!(names.of(&l.under, "container/slot/saddle").is_empty());
        let nautilus = Mount::new("minecraft:nautilus", 89, 0, state, &Default::default()).unwrap();
        let v = view(Kind::Mount(nautilus), Vec::new(), None);
        let (l, (x, y)) = draw(&names, &v, (0, 0));
        assert!(names.of(&l.under, "container/horse/chest_slots").is_empty());
        assert_eq!(names.of(&l.under, "container/slot").len(), 2);
        assert_eq!(
            names.of(&l.under, "container/slot/saddle"),
            [[x + 8, y + 18, 16, 16]]
        );
        assert_eq!(
            names
                .of(&l.under, "container/slot/nautilus_armor_inventory")
                .len(),
            1
        );
    }

    fn station() -> StationView {
        StationView {
            experience_level: 10,
            ..StationView::default()
        }
    }

    #[test]
    fn an_enchanting_tables_offers_are_coloured_by_what_they_cost() {
        let names = Names(RefCell::new(Vec::new()));
        let mut data = vec![0, 5, 30, 1234, -1, -1, -1, -1, -1, -1];
        let mut v = view(Kind::Enchantment, data.clone(), Some(station()));
        v.stacks[1] = Stack::empty();
        let (l, (x, y)) = draw(&names, &v, (0, 0));
        let slot = |n: &str| names.of(&l.under, &format!("container/enchanting_table/{n}"));
        // No lapis: every offer is off; the first costs nothing and shows nothing.
        assert_eq!(slot("enchantment_slot_disabled").len(), 3);
        assert_eq!(slot("level_2_disabled"), [[x + 61, y + 34, 16, 16]]);
        let t = texts(&l);
        let cost = t.iter().find(|t| t.0 == "5").unwrap();
        assert_eq!(
            (cost.1, cost.2, cost.3),
            (x + 80 + 86 - 6, y + 14 + 19 + 9, 0xFF40_7F10)
        );
        // The words, in the alt font, no wider than the room the cost leaves.
        let words = t.iter().find(|t| t.4).unwrap();
        assert_eq!((words.1, words.2), (x + 80, y + 35));
        assert_eq!(words.3, 0xFF00_0000 | (0x68_5E4A & 0xFE_FEFE) >> 1);
        let width: usize = words.0.chars().map(|c| if c == ' ' { 4 } else { 6 }).sum();
        assert!(width <= 80 && width > 80 - 6 - 4, "{}", words.0);
        // The same seed, the same words.
        let again = texts(&draw(&names, &v, (0, 0)).0);
        assert_eq!(again.iter().find(|t| t.4).unwrap().0, words.0);
        // Lapis enough for the second, levels enough: it is on, and lit under the
        // pointer, its words in yellow.
        data[0] = 0;
        let mut v = view(Kind::Enchantment, data, Some(station()));
        v.stacks[1] = ruthenium_sim::item::Items::default().new_stack(1014, 2);
        let (l, _) = draw(&names, &v, (x + 70, y + 40));
        let slot = |n: &str| names.of(&l.under, &format!("container/enchanting_table/{n}"));
        assert_eq!(
            slot("enchantment_slot_highlighted"),
            [[x + 60, y + 33, 108, 19]]
        );
        assert_eq!(slot("level_2"), [[x + 61, y + 34, 16, 16]]);
        let t = texts(&l);
        assert_eq!(t.iter().find(|t| t.0 == "5").unwrap().3, 0xFF80_FF20);
        assert_eq!(t.iter().find(|t| t.4).unwrap().3, 0xFFFF_FF80);
    }

    #[test]
    fn a_beacons_buttons_show_what_they_are() {
        let names = Names(RefCell::new(Vec::new()));
        let button = |kind, x, y, active, selected| Button {
            kind,
            x,
            y,
            width: 22,
            height: 22,
            visible: true,
            active,
            selected,
            focused: false,
        };
        let (bx, by) = ((400 - 230) / 2, (300 - 219) / 2);
        let speed = ButtonKind::BeaconEffect {
            effect: 0,
            primary: true,
            tier: 0,
            upgrade: false,
        };
        let haste = ButtonKind::BeaconEffect {
            effect: 2,
            primary: true,
            tier: 0,
            upgrade: false,
        };
        let st = StationView {
            buttons: vec![
                button(speed, bx + 53, by + 22, true, true),
                button(haste, bx + 77, by + 22, true, false),
                button(ButtonKind::BeaconConfirm, bx + 164, by + 107, false, false),
            ],
            ..station()
        };
        let v = view(Kind::Beacon, vec![1, 1, 0], Some(st));
        // Over haste: lit, with its name beside it.
        let (l, front, (x, y)) = draw_layers(&names, &v, (bx + 80, by + 30));
        let b = |n: &str| names.of(&l.under, &format!("container/beacon/{n}"));
        assert_eq!(b("button_selected"), [[x + 53, y + 22, 22, 22]]);
        assert_eq!(b("button_highlighted"), [[x + 77, y + 22, 22, 22]]);
        assert_eq!(b("button_disabled"), [[x + 164, y + 107, 22, 22]]);
        assert_eq!(
            names.of(&l.under, "mob_effect/haste"),
            [[x + 79, y + 24, 18, 18]]
        );
        assert_eq!(b("confirm"), [[x + 166, y + 109, 18, 18]]);
        let t = texts(&l);
        // The two labels instead of the title, and the tooltip over everything.
        assert!(!t.iter().any(|t| t.0 == "Title"));
        let primary = &t[0];
        assert_eq!(
            (primary.1, primary.2, primary.3),
            (x + 62 - primary.0.len() as i32 * 3, y + 10, 0xFFE0_E0E0)
        );
        assert_eq!(texts(&front)[0].0, "effect.minecraft.haste");
        // One line: eight high, and twelve more all round.
        let w = "effect.minecraft.haste".len() as i32 * 6;
        let ground = names.of(&front.over, "tooltip/background");
        assert_eq!(
            (ground.len(), ground[0][2], ground[0][3]),
            (1, w + 24, 8 + 24)
        );
    }

    /// A stack on the cursor over another slot's count: the slots' items and counts
    /// are laid out first, the carried stack and its own count over all of them
    /// (`extractCarriedItem`'s `nextStratum`), so the digits below don't show
    /// through it.
    #[test]
    fn the_stack_on_the_cursor_lies_over_the_slots_counts() {
        let names = Names(RefCell::new(Vec::new()));
        let mut v = view(Kind::Chest(3), Vec::new(), None);
        let stack = |count| Stack {
            identity: 1,
            item: 1,
            count,
            ..Stack::empty()
        };
        v.stacks[0] = stack(5);
        v.carried = stack(3);
        let (sx, sy, _) = v.slots[0];
        let (left, top) = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
        // The pointer over the slot's digits.
        let mouse = (left + sx + 14, top + sy + 12);
        let (back, front, _) = draw_layers(&names, &v, mouse);
        let at =
            |l: &HudLayout| -> Vec<(i32, i32)> { l.items.iter().map(|i| (i.x, i.y)).collect() };
        assert_eq!(at(&back), [(left + sx, top + sy)]);
        assert_eq!(at(&front), [(mouse.0 - 8, mouse.1 - 8)]);
        let digits = |l: &HudLayout| -> Vec<String> { texts(l).into_iter().map(|t| t.0).collect() };
        assert!(digits(&back).contains(&"5".to_string()));
        assert_eq!(digits(&front), ["3"]);
    }

    #[test]
    fn a_lecterns_book_shows_its_page() {
        let names = Names(RefCell::new(Vec::new()));
        let pages: Arc<[Arc<Tag>]> = vec![
            Arc::new(Tag::String("first".into())),
            Arc::new(Tag::String(
                "a second page that is longer than one line of it".into(),
            )),
            Arc::new(Tag::String("line\n".repeat(20))),
        ]
        .into();
        let (bl, bt) = ((400 - 192) / 2, 2);
        let st = StationView {
            pages,
            page: 1,
            buttons: vec![
                Button {
                    kind: ButtonKind::PageBack,
                    x: bl + 43,
                    y: bt + 157,
                    width: 23,
                    height: 13,
                    visible: true,
                    active: true,
                    selected: false,
                    focused: false,
                },
                Button {
                    kind: ButtonKind::Done,
                    x: 200 - 98 - 2,
                    y: 196,
                    width: 98,
                    height: 20,
                    visible: true,
                    active: true,
                    selected: false,
                    focused: false,
                },
            ],
            ..station()
        };
        let v = view(Kind::Lectern, vec![1], Some(st));
        let (l, _) = draw(&names, &v, (bl + 50, bt + 160));
        assert_eq!(l.under.quads().iter().filter(|q| q.texture == 3).count(), 1);
        assert_eq!(
            names.of(&l.under, "widget/page_backward_highlighted"),
            [[bl + 43, bt + 157, 23, 13]]
        );
        assert_eq!(names.of(&l.under, "widget/button"), [[100, 196, 98, 20]]);
        let t = texts(&l);
        // Done in the middle of its button; the indicator to the right; the page's
        // lines 114 wide at most, in black.
        let done = t.iter().find(|t| t.0 == "gui.done").unwrap();
        assert_eq!((done.1, done.2), (100 + 49 - 24, 196 + 6));
        let indicator = t
            .iter()
            .find(|t| t.0.starts_with("book.pageIndicator"))
            .unwrap();
        assert_eq!(indicator.1 + indicator.0.len() as i32 * 6, bl + 148);
        let lines: Vec<_> = t.iter().filter(|t| t.1 == bl + 36).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            (lines[0].2, lines[1].2, lines[0].3),
            (bt + 30, bt + 39, 0xFF00_0000)
        );
        assert!(lines.iter().all(|l| l.0.len() * 6 <= 114));
        // No slots: nothing of a window.
        assert!(
            names
                .of(&l.under, "container/slot_highlight_back")
                .is_empty()
        );
        // A page of twenty lines shows fourteen.
        let mut v = v;
        if let Some(st) = &mut v.station {
            st.page = 2;
        }
        let (l, _) = draw(&names, &v, (0, 0));
        assert_eq!(texts(&l).iter().filter(|t| t.1 == bl + 36).count(), 14);
    }

    #[test]
    fn lectern_book_screen_applies_nick_hider_dynamically_and_preserves_styles() {
        use ruthenium_protocol::text::nick::NickSwap;
        let names = Names(RefCell::new(Vec::new()));
        let sprites = names.sprites();
        let font = font();
        let bl = (320 - 192) / 2;

        let mut page = Compound::new();
        page.put("text", Tag::String("Welcome Developer and AltNick".into()));
        page.put("color", Tag::String("dark_green".into()));
        let st = StationView {
            pages: vec![Arc::new(Tag::Compound(page))].into(),
            page: 0,
            ..station()
        };
        let v = view(Kind::Lectern, vec![1], Some(st));
        let mut memory = HudMemory::default();
        let nick = NickSwap::of(&["Developer", "AltNick"], "You").unwrap();
        memory.nick_set(Some(&nick));

        let draw_once = |memory: &mut HudMemory| {
            let mut l = HudLayout::new();
            let mut front = HudLayout::new();
            let mut stacks = Vec::new();
            l.container(
                &sprites,
                &font,
                &(),
                memory,
                &ContainerDraw {
                    view: &v,
                    width: 320,
                    height: 240,
                    mouse: (0, 0),
                    background: Some(3),
                    recipe_book_background: None,
                    partial: 0.0,
                    alt_font: None,
                    preview: None,
                    map_pictures: None,
                    gui_banner_pictures: None,
                },
                &mut stacks,
                &mut front,
            );
            l
        };

        let l = draw_once(&mut memory);
        let page_lines: Vec<_> = l.texts[..l.texts_used]
            .iter()
            .filter(|t| t.x as i32 == bl + 36)
            .collect();
        let shown: String = page_lines
            .iter()
            .map(|t| {
                t.line
                    .as_ref()
                    .unwrap()
                    .chars
                    .iter()
                    .map(|(c, _)| *c)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(shown, "Welcome You and You");
        for t in &page_lines {
            for &(_, s) in &t.line.as_ref().unwrap().chars {
                assert_eq!(s.color, Some(0x00AA00));
            }
        }

        // Clearing Nick Hider restores the original page text immediately.
        memory.nick_set(None);
        let l2 = draw_once(&mut memory);
        let shown2: String = l2.texts[..l2.texts_used]
            .iter()
            .filter(|t| t.x as i32 == bl + 36)
            .map(|t| {
                t.line
                    .as_ref()
                    .unwrap()
                    .chars
                    .iter()
                    .map(|(c, _)| *c)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(shown2, "Welcome Developer and AltNick");
    }

    #[test]
    fn a_nautilus_has_no_chest() {
        let names = Names(RefCell::new(Vec::new()));
        let state = MountState {
            alive: true,
            baby: false,
            tamed: true,
        };
        // (Even should the server say it has columns.)
        let nautilus = Mount::new("minecraft:nautilus", 89, 3, state, &Default::default()).unwrap();
        let v = view(Kind::Mount(nautilus), Vec::new(), None);
        let (l, _) = draw(&names, &v, (0, 0));
        assert!(names.of(&l.under, "container/horse/chest_slots").is_empty());
    }
    /// A stack of the item named `name` (registry id `item`), with `map_id` `map`.
    fn map_stack(name: &'static str, item: i32, map: Option<i32>) -> Stack {
        use ruthenium_data::v26_3::registries::DataComponentType;
        use ruthenium_protocol::item::{Component, ComponentPatch};
        let kind = DataComponentType::MapId.id() as i32;
        let added = map.map(|m| {
            let mut data = Vec::new();
            ruthenium_protocol::wire::write_varint(&mut data, m);
            (kind, Component::Other { kind, data })
        });
        Stack {
            identity: 1,
            item,
            count: 1,
            patch: Arc::new(ComponentPatch {
                added: added.into_iter().collect(),
                ..ComponentPatch::default()
            }),
            c: Arc::new(ruthenium_sim::item::Components {
                name,
                ..Default::default()
            }),
        }
    }

    const FILLED_MAP: i32 = 1000;

    /// A cartography table with map 5 (of scale `scale`, `locked`) in its first slot
    /// and `addition` in its second; the map is extendable unless `fixed`.
    fn cartography(addition: Option<&'static str>, fixed: bool) -> ContainerView {
        use ruthenium_sim::menu::work::{self, Station};
        let mut v = view(Kind::Station(Station::Cartography), Vec::new(), None);
        v.stacks[0] = map_stack("minecraft:filled_map", FILLED_MAP, Some(5));
        if let Some(name) = addition {
            v.stacks[1] = map_stack(name, 2, None);
        }
        let mut w = work::State::new(Station::Cartography, 1);
        let mut tags = std::collections::HashMap::new();
        let extendable = if fixed { vec![] } else { vec![FILLED_MAP] };
        tags.insert("minecraft:extendable_maps".to_owned(), extendable);
        w.data = Arc::new(work::WorkData {
            tags: [("minecraft:item".to_owned(), tags)].into(),
            ..Default::default()
        });
        v.work = Some(Arc::new(w));
        v
    }

    /// Map 5's data: a player's mark (not drawn in the GUI, as on a framed map) and a
    /// frame's at the middle, and a banner named "Base" at (20, -40), turned a half.
    fn maps(scale: i8, locked: bool) -> ruthenium_sim::map::MapsView {
        use ruthenium_data::v26_3::registries::MapDecorationType as T;
        use ruthenium_sim::map::{Decoration, MapData};
        let mut data = MapData::for_client(scale, locked);
        let mark = |kind, x, y, rot, name: Option<&str>| Decoration {
            kind,
            x,
            y,
            rot,
            name: name.map(|n| Arc::new(Tag::String(n.into()))),
        };
        data.decorations = vec![
            mark(T::Player, 0, 0, 0, None),
            mark(T::Frame, 0, 0, 0, None),
            mark(T::BannerRed, 20, -40, 8, Some("Base")),
        ];
        ruthenium_sim::map::MapsView {
            store: 1,
            maps: [(5, Arc::new(data))].into(),
        }
    }

    /// Lays out a cartography table whose map's picture is texture 9, with one-texel
    /// decoration sprites (the player's red, the banner's blue).
    fn draw_cartography(
        names: &Names,
        v: &ContainerView,
        maps: &ruthenium_sim::map::MapsView,
    ) -> (HudLayout, (i32, i32)) {
        let sprites = names.sprites();
        let font = font();
        let decorations = crate::hud::MapDecorationSprites::of(&[
            ("player", 1, 1, vec![0xFFFF_0000]),
            ("frame", 1, 1, vec![0xFF00_FF00]),
            ("red_banner", 1, 1, vec![0xFF00_00FF]),
        ]);
        let mut layout = HudLayout::default();
        let d = ContainerDraw {
            view: v,
            width: 400,
            height: 300,
            mouse: (0, 0),
            background: Some(3),
            recipe_book_background: None,
            partial: 0.0,
            alt_font: None,
            preview: None,
            map_pictures: Some(crate::hud::MapPictures {
                maps,
                textures: &[(5, 9)],
                decorations: Some(&decorations),
            }),
            gui_banner_pictures: None,
        };
        layout.container(
            &sprites,
            &font,
            &(),
            &mut HudMemory::default(),
            &d,
            &mut Vec::new(),
            &mut HudLayout::default(),
        );
        let corner = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
        (layout, corner)
    }

    /// The map pictures' quads (texture 9) of a list: left, top, side.
    fn map_quads(list: &DrawList) -> Vec<[f32; 3]> {
        (list.quads().iter())
            .filter(|q| q.texture == 9)
            .map(|q| [q.rect[0], q.rect[1], q.rect[2] - q.rect[0]])
            .collect()
    }

    /// `CartographyTableScreen.extractResultingMap`: each way the table can show its
    /// result, with the map at its place and scale; the second copy of a duplicated map
    /// is a stratum higher, over the first's names.
    #[test]
    fn the_cartography_table_shows_the_resulting_map() {
        let maps = maps(0, false);
        let near = |a: &[[f32; 3]], b: &[[f32; 3]]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-3))
        };
        let names = Names(RefCell::new(Vec::new()));
        let (l, (x, y)) = draw_cartography(&names, &cartography(None, false), &maps);
        let (xf, yf) = (x as f32, y as f32);
        assert_eq!(
            names.of(&l.under, "container/cartography_table/map"),
            [[x + 67, y + 13, 66, 66]]
        );
        assert!(near(
            &map_quads(&l.under),
            &[[xf + 71.0, yf + 17.0, 128.0 * 0.45]]
        ));
        assert!(
            names
                .of(&l.under, "container/cartography_table/error")
                .is_empty()
        );

        let names = Names(RefCell::new(Vec::new()));
        let (l, _) = draw_cartography(&names, &cartography(Some("minecraft:paper"), false), &maps);
        assert_eq!(
            names.of(&l.under, "container/cartography_table/scaled_map"),
            [[x + 67, y + 13, 66, 66]]
        );
        assert!(near(
            &map_quads(&l.under),
            &[[xf + 85.0, yf + 31.0, 128.0 * 0.226]]
        ));

        let names = Names(RefCell::new(Vec::new()));
        let (l, _) = draw_cartography(&names, &cartography(Some("minecraft:map"), false), &maps);
        let dup = "container/cartography_table/duplicated_map";
        assert_eq!(names.of(&l.under, dup), [[x + 83, y + 13, 50, 66]]);
        assert_eq!(names.of(&l.over, dup), [[x + 67, y + 29, 50, 66]]);
        assert!(near(
            &map_quads(&l.under),
            &[[xf + 86.0, yf + 16.0, 128.0 * 0.34]]
        ));
        assert!(near(
            &map_quads(&l.over),
            &[[xf + 70.0, yf + 32.0, 128.0 * 0.34]]
        ));
        // The first copy's name lies under the second copy's window.
        let first_name = l.texts[..l.texts_used].iter().map(|t| t.at).min().unwrap();
        let second_window = (l.over.quads().iter())
            .position(|q| q.texture == 7)
            .unwrap();
        assert!(first_name <= second_window);

        let names = Names(RefCell::new(Vec::new()));
        let (l, _) = draw_cartography(
            &names,
            &cartography(Some("minecraft:glass_pane"), false),
            &maps,
        );
        assert_eq!(
            names.of(&l.under, "container/cartography_table/map"),
            [[x + 67, y + 13, 66, 66]]
        );
        assert_eq!(
            names.of(&l.under, "container/cartography_table/locked"),
            [[x + 118, y + 60, 10, 14]]
        );
        assert!(near(
            &map_quads(&l.under),
            &[[xf + 71.0, yf + 17.0, 128.0 * 0.45]]
        ));
    }

    /// The error, as `extractBackground` chooses it: a locked map can't be scaled or
    /// locked again, nor a map at the largest scale or one not in `extendable_maps` be
    /// scaled; the result is then the plain map (or the locked one). A map whose data the
    /// server hasn't sent shows no error and no map.
    #[test]
    fn the_cartography_table_refuses_as_vanilla_does() {
        let error = "container/cartography_table/error";
        let cases = [
            // (addition, locked, scale, fixed): errors, scaled window shown.
            (Some("minecraft:paper"), true, 0, false, 1, false),
            (Some("minecraft:glass_pane"), true, 0, false, 1, false),
            (Some("minecraft:map"), true, 0, false, 0, false),
            (None, true, 0, false, 0, false),
            (Some("minecraft:paper"), false, 4, false, 1, false),
            (Some("minecraft:paper"), false, 3, false, 0, true),
            (Some("minecraft:paper"), false, 0, true, 1, false),
            // Locked and at the largest scale: both blits.
            (Some("minecraft:paper"), true, 4, false, 2, false),
        ];
        for (addition, locked, scale, fixed, errors, scaled) in cases {
            let names = Names(RefCell::new(Vec::new()));
            let maps = maps(scale, locked);
            let (l, (x, y)) = draw_cartography(&names, &cartography(addition, fixed), &maps);
            let case = format!("{addition:?} locked {locked} scale {scale} fixed {fixed}");
            assert_eq!(
                names.of(&l.under, error),
                vec![[x + 35, y + 31, 28, 21]; errors],
                "{case}"
            );
            let shown = !names
                .of(&l.under, "container/cartography_table/scaled_map")
                .is_empty();
            assert_eq!(shown, scaled, "{case}");
            assert_eq!(map_quads(&l.under).len(), 1, "{case}");
        }
        // No data: no error, no map, the scaled window all the same.
        let names = Names(RefCell::new(Vec::new()));
        let none = ruthenium_sim::map::MapsView::default();
        let (l, _) = draw_cartography(&names, &cartography(Some("minecraft:paper"), true), &none);
        assert!(names.of(&l.under, error).is_empty());
        assert!(
            !names
                .of(&l.under, "container/cartography_table/scaled_map")
                .is_empty()
        );
        assert!(map_quads(&l.under).is_empty());
        assert!(l.texts[..l.texts_used].iter().all(|t| t.scale == 1.0));
    }

    /// `GuiGraphicsExtractor.map`'s decorations: those shown on a framed map only, at their
    /// place; a banner's name under it, two thirds of the font's size at most (25 map
    /// pixels wide), white without a shadow on a dark ground.
    #[test]
    fn a_maps_decorations_and_names_are_where_vanilla_draws_them() {
        let names = Names(RefCell::new(Vec::new()));
        let maps = maps(0, false);
        let (l, (x, y)) = draw_cartography(&names, &cartography(None, false), &maps);
        let (x, y, k) = (x as f32 + 71.0, y as f32 + 17.0, 0.45);
        let shapes: Vec<_> = l.under.quads().iter().filter(|q| q.is_shape()).collect();
        // The frame's and the banner's texels; the player's is left out.
        assert_eq!(
            shapes.iter().map(|q| q.color).collect::<Vec<_>>(),
            [0xFF00_FF00, 0xFF00_00FF]
        );
        let centre = |q: &crate::draw::Quad| {
            let c = q.corners();
            [0, 1].map(|a| c.iter().map(|p| p[a]).sum::<f32>() / 4.0)
        };
        // A one-texel sprite fills its square, centred half a map pixel left of and below
        // the mark (`translate(-0.125, 0.125)` at four times the size); the banner's is
        // turned a half, so above and right.
        let [px, py] = centre(shapes[0]);
        assert!((px - (x + k * 63.5)).abs() < 1e-3 && (py - (y + k * 64.5)).abs() < 1e-3);
        let [bx, by] = centre(shapes[1]);
        assert!((bx - (x + k * 74.5)).abs() < 1e-3 && (by - (y + k * 43.5)).abs() < 1e-3);
        // "Base": 24 wide, so at two thirds the size, its middle under the banner.
        let t: Vec<_> = (l.texts[..l.texts_used].iter())
            .filter(|t| t.line.as_ref().is_some_and(|l| l.width == 24))
            .collect();
        assert_eq!(t.len(), 1);
        let s = 6.0 / 9.0;
        let (tx, ty) = (x + k * (74.0 - 24.0 * s / 2.0), y + k * (44.0 + 4.0));
        assert!((t[0].x - tx).abs() < 1e-3 && (t[0].y - ty).abs() < 1e-3);
        assert!((t[0].scale - k * s).abs() < 1e-6);
        assert_eq!((t[0].color, t[0].shadow), (0xFFFF_FFFF, false));
        let ground = l.over.quads()[t[0].at - 1];
        let gs = k * s;
        let want = [tx - gs, ty - gs, tx + gs * 24.0, ty + gs * 9.0];
        assert!(
            ground
                .rect
                .iter()
                .zip(want)
                .all(|(a, b)| (a - b).abs() < 1e-3)
        );
        assert_eq!(ground.color, 0x8000_0000);
    }
}
