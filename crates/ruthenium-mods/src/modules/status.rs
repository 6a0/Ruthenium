//! The player's own state: its effects, and what it wears and holds.

use crate::module::SPACE_STYLE;
use std::cmp::Ordering;

use ruthenium_sim::hud::HudEffect;
use ruthenium_sim::item::Stack;
use ruthenium_ui::hud::{HudSprite, effect_alpha, effect_order};
use ruthenium_ui::modern::Symbol;

use super::{BACKGROUND, COLOUR, LINE_SETTINGS, PAD_X, PAD_Y, SHADOW, colour};
use crate::module::{
    Category, GLYPH_HEIGHT, HudCtx, HudModule, Kind, LINE_HEIGHT, Painter, SettingDef, StatusEffect,
};
use crate::place::{Anchor, Placement};

/// What `effect.duration.infinite` says in English (`en_us.json:3647`).
const INFINITE: &str = "\u{221E}";

/// `MobEffectUtil.formatDuration` at a scale of 1 (`MobEffectUtil.java:16`):
/// `effect.duration.infinite` in the menus' language (`∞`) for an effect that does not
/// end, else `StringUtil.formatTickDuration` (`StringUtil.java:14`):
/// minutes and seconds, each of two digits, and the hours before them if there are any.
pub(crate) fn effects_duration(ticks: i32, tick_rate: f32) -> String {
    if ticks == -1 {
        return ruthenium_ui::lang::tr("effect.duration.infinite", INFINITE).into_owned();
    }
    let seconds = (ticks as f32 / tick_rate.max(1.0)).floor() as i32;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// `ARGB.white(alpha)`.
fn white(alpha: f32) -> u32 {
    ((alpha * 255.0).floor() as u32) << 24 | 0x00FF_FFFF
}

/// An icon's side, the room between an icon and its words, and between entries.
const ICON: f32 = 18.0;
const ICON_GAP: f32 = 4.0;
const ENTRY_GAP: f32 = 2.0;
const ROW_GAP: f32 = 6.0;

#[derive(Debug)]
pub(crate) struct PotionEffects;

/// Its settings past the first three, in order.
const EFFECTS_LAYOUT: usize = LINE_SETTINGS;
const EFFECTS_ICON: usize = LINE_SETTINGS + 1;
const EFFECTS_NAME: usize = LINE_SETTINGS + 2;
const EFFECTS_TIME: usize = LINE_SETTINGS + 3;
const EFFECTS_SORT: usize = LINE_SETTINGS + 4;
const EFFECTS_BLINK: usize = LINE_SETTINGS + 5;
const EFFECTS_HIDDEN: usize = LINE_SETTINGS + 6;
const EFFECTS_TIME_COLOUR: usize = LINE_SETTINGS + 7;

/// The colour the inventory writes an effect's time left in (`EffectsInInventory.java:118`).
const TIME_GREY: u32 = 0xFF80_8080;

/// What the editor shows while the player has no effects: one that lasts, one ending,
/// one that does not end.
const PREVIEW: [(HudEffect, &str); 3] = [
    (
        HudEffect {
            id: 0,
            amplifier: 1,
            duration: 1800,
            ambient: false,
            show_icon: true,
        },
        "Speed II",
    ),
    (
        HudEffect {
            id: 9,
            amplifier: 0,
            duration: 900,
            ambient: false,
            show_icon: true,
        },
        "Regeneration",
    ),
    (
        HudEffect {
            id: 15,
            amplifier: 0,
            duration: -1,
            ambient: false,
            show_icon: true,
        },
        "Night Vision",
    ),
];

/// The order of two effects as `sort` says: the inventory's (`compareTo`), the time
/// left (the nearest end first, those that do not end last), or the name.
fn effects_cmp(sort: usize, a: &StatusEffect<'_>, b: &StatusEffect<'_>) -> Ordering {
    let game = effect_order(&a.effect, &b.effect);
    match sort {
        1 => {
            let left = |e: &StatusEffect<'_>| {
                if e.effect.duration == -1 {
                    i32::MAX
                } else {
                    e.effect.duration
                }
            };
            left(a).cmp(&left(b)).then(game)
        }
        2 => a.name.cmp(b.name).then(game),
        _ => game,
    }
}

impl HudModule for PotionEffects {
    fn id(&self) -> &'static str {
        "potion_effects"
    }
    fn category(&self) -> Category {
        Category::Status
    }
    fn symbol(&self) -> Symbol {
        Symbol::Effects
    }
    fn name(&self) -> &'static str {
        "Potion Effects"
    }
    fn about(&self) -> &'static str {
        "Your effects, their levels and the time they have left"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Left, 4.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 8 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "layout",
                "Layout",
                "",
                &[("vertical", "Vertical"), ("horizontal", "Horizontal")],
            ),
            SettingDef::switch(
                "icon",
                "Icon",
                "The effect's icon, as the game draws it",
                true,
            ),
            SettingDef::switch("name", "Name", "Its name and level", true),
            SettingDef::switch("time", "Time Left", "As the inventory writes it", true),
            SettingDef::choice(
                "sort",
                "Order",
                "",
                &[("game", "Game's"), ("time", "Time Left"), ("name", "Name")],
            ),
            SettingDef::switch(
                "blink",
                "Blink When Ending",
                "The icon fades in and out in its last ten seconds, as the game's",
                true,
            ),
            SettingDef::switch(
                "hidden",
                "Hidden Effects",
                "Effects whose icon the server hides (the game's corner leaves them out)",
                false,
            ),
            SettingDef::colour("time_color", "Time Colour", "", TIME_GREY),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let value = |i: usize| values.get(i).copied().unwrap_or(0);
        let hidden_too = value(EFFECTS_HIDDEN) != 0;
        let mut shown: Vec<StatusEffect<'_>> = cx
            .effects
            .iter()
            .filter(|e| hidden_too || e.effect.show_icon)
            .copied()
            .collect();
        if shown.is_empty() && cx.preview {
            shown.extend(
                PREVIEW
                    .iter()
                    .map(|&(effect, name)| StatusEffect { effect, name }),
            );
        }
        if shown.is_empty() {
            return None;
        }
        let sort = value(EFFECTS_SORT);
        shown.sort_by(|a, b| effects_cmp(sort, a, b));
        // While it shows them, the game's own icons in the corner would only repeat them.
        p.hide_vanilla_effects();
        let (name, time) = (value(EFFECTS_NAME) != 0, value(EFFECTS_TIME) != 0);
        // With nothing else chosen, the icon.
        let icon = value(EFFECTS_ICON) != 0 || !(name || time);
        let words = usize::from(name) + usize::from(time);
        let words_h = if words == 0 {
            0.0
        } else {
            GLYPH_HEIGHT + (words - 1) as f32 * LINE_HEIGHT
        };
        let entry_h = if icon { ICON } else { words_h };
        let texts: Vec<(String, String)> = shown
            .iter()
            .map(|e| {
                (
                    e.name.to_owned(),
                    effects_duration(e.effect.duration, cx.tick_rate),
                )
            })
            .collect();
        let widths: Vec<f32> = texts
            .iter()
            .map(|(n, t)| {
                let n = if name { p.width(n) } else { 0.0 };
                let t = if time { p.width(t) } else { 0.0 };
                let words = n.max(t);
                match (icon, words > 0.0) {
                    (true, true) => ICON + ICON_GAP + words,
                    (true, false) => ICON,
                    (false, _) => words,
                }
            })
            .collect();
        let horizontal = value(EFFECTS_LAYOUT) == 1;
        let inner = if horizontal {
            [
                widths.iter().sum::<f32>() + (widths.len() - 1) as f32 * ROW_GAP,
                entry_h,
            ]
        } else {
            [
                widths.iter().copied().fold(0.0, f32::max),
                shown.len() as f32 * (entry_h + ENTRY_GAP) - ENTRY_GAP,
            ]
        };
        let size = [inner[0] + 2.0 * PAD_X, inner[1] + 2.0 * PAD_Y];
        if value(0) != 0 {
            p.ground(0.0, 0.0, size[0], size[1]);
        }
        let shadow = value(1) != 0;
        let (name_colour, time_colour) = (colour(values, 2), value(EFFECTS_TIME_COLOUR) as u32);
        let blink = value(EFFECTS_BLINK) != 0;
        let (mut x, mut y) = (PAD_X, PAD_Y);
        for ((e, (n, t)), w) in shown.iter().zip(&texts).zip(&widths) {
            let mut tx = x;
            if icon {
                let alpha = if blink { effect_alpha(&e.effect) } else { 1.0 };
                p.sprite(
                    HudSprite::Effect(e.effect.id),
                    x,
                    y,
                    ICON,
                    ICON,
                    white(alpha),
                );
                tx += ICON + ICON_GAP;
            }
            // The words in the middle of the entry's height, on whole units.
            let mut ty = y + ((entry_h - words_h) / 2.0).floor();
            if name {
                p.text(format_args!("{n}"), tx, ty, name_colour, shadow);
                ty += LINE_HEIGHT;
            }
            if time {
                p.text(format_args!("{t}"), tx, ty, time_colour, shadow);
            }
            if horizontal {
                x += w + ROW_GAP;
            } else {
                y += entry_h + ENTRY_GAP;
            }
        }
        Some(size)
    }
}

#[derive(Debug)]
pub(crate) struct ArmourStatus;

/// Its settings past the first three, in order.
const ARMOUR_LAYOUT: usize = LINE_SETTINGS;
const ARMOUR_WORN: usize = LINE_SETTINGS + 1;
const ARMOUR_MAIN: usize = LINE_SETTINGS + 2;
const ARMOUR_OFF: usize = LINE_SETTINGS + 3;
const ARMOUR_DURABILITY: usize = LINE_SETTINGS + 4;
const ARMOUR_COUNT: usize = LINE_SETTINGS + 5;
const ARMOUR_WARN_BELOW: usize = LINE_SETTINGS + 6;
const ARMOUR_WARN_COLOUR: usize = LINE_SETTINGS + 7;

/// A slot's side and the room between two; in a row with words under them, between
/// two columns.
const SLOT: f32 = 16.0;
const SLOT_GAP: f32 = 2.0;
const COLUMN_GAP: f32 = 5.0;
/// The room between an item and its words beside it, or above them.
const WORDS_GAP: f32 = 3.0;

const WARN_BELOW: Kind = Kind::Slider {
    min: 0,
    max: 50,
    step: 5,
    suffix: "%",
};

/// What a slot shows: its stack, or the empty slot's mark (in the editor); the number
/// over the item, if not its own count; the words beside it, and their colour.
struct Shown<'a> {
    stack: Option<&'a Stack>,
    mark: u8,
    count: Option<String>,
    words: String,
    colour: u32,
}

/// How worn a stack is in words (`number`: what is left of it; else what is left in
/// hundredths, at least one while anything is), and whether that is below `warn` hundredths.
fn armour_durability(stack: &Stack, number: bool, warn: i32) -> Option<(String, bool)> {
    let c = &stack.c;
    let max = c.max_damage.filter(|_| c.damageable())?;
    if max <= 0 {
        return None;
    }
    let left = (max - c.damage.unwrap_or(0)).max(0);
    let low = i64::from(left) * 100 < i64::from(warn) * i64::from(max);
    let words = if number {
        left.to_string()
    } else {
        let hundredths = (i64::from(left) * 100 / i64::from(max)) as i32;
        format!("{}%", if left > 0 { hundredths.max(1) } else { 0 })
    };
    Some((words, low))
}

impl HudModule for ArmourStatus {
    fn id(&self) -> &'static str {
        "armour_status"
    }
    fn category(&self) -> Category {
        Category::Status
    }
    fn symbol(&self) -> Symbol {
        Symbol::Armour
    }
    fn name(&self) -> &'static str {
        "Armour Status"
    }
    fn about(&self) -> &'static str {
        "What you wear and hold, how worn it is and how many you have"
    }
    fn default_placement(&self) -> Placement {
        // Beside the keystrokes, clear of the hotbar.
        Placement::new(Anchor::BottomRight, -66.0, -4.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 8 + 1] = [
            SettingDef {
                default: 0,
                ..BACKGROUND
            },
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "layout",
                "Layout",
                "",
                &[("vertical", "Vertical"), ("horizontal", "Horizontal")],
            ),
            SettingDef::switch("armour", "Armour", "The four pieces you wear", true),
            SettingDef::switch("main_hand", "Main Hand", "What your main hand holds", true),
            SettingDef::switch("off_hand", "Off Hand", "What your other hand holds", true),
            SettingDef {
                default: 1,
                ..SettingDef::choice(
                    "durability",
                    "Durability",
                    "The item's own bar, or with what is left of it beside",
                    &[("bar", "Bar"), ("number", "Number"), ("percent", "Percent")],
                )
            },
            SettingDef::switch(
                "count",
                "Inventory Count",
                "How many of what a hand holds you have in all (arrows for a bow)",
                false,
            ),
            SettingDef {
                key: "warn_below",
                label: "Warn Below",
                detail: "",
                kind: WARN_BELOW,
                default: 2,
            },
            SettingDef::colour("warn_color", "Warning Colour", "", 0xFFFF_5555),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let value = |i: usize| values.get(i).copied().unwrap_or(0);
        let empty = Stack::empty();
        let (armour, hands, counts) = match cx.equipment {
            Some(e) => (e.armour, e.hands, e.held_counts),
            None if cx.preview => ([&empty; 4], [&empty; 2], [0; 2]),
            None => return None,
        };
        let durability = value(ARMOUR_DURABILITY);
        let warn = match WARN_BELOW {
            Kind::Slider { min, step, .. } => min + value(ARMOUR_WARN_BELOW) as i32 * step,
            _ => 0,
        };
        let text = colour(values, 2);
        let warn_colour = value(ARMOUR_WARN_COLOUR) as u32;
        let mut slots: Vec<(&Stack, u8, Option<i32>)> = Vec::with_capacity(6);
        if value(ARMOUR_WORN) != 0 {
            slots.extend(armour.iter().enumerate().map(|(i, s)| (*s, i as u8, None)));
        }
        let count = value(ARMOUR_COUNT) != 0;
        for (i, on) in [(0, ARMOUR_MAIN), (1, ARMOUR_OFF)] {
            if value(on) != 0 {
                slots.push((hands[i], 4 + i as u8, count.then_some(counts[i])));
            }
        }
        let shown: Vec<Shown<'_>> = slots
            .into_iter()
            .filter(|(s, ..)| cx.preview || !s.is_empty())
            .map(|(stack, mark, total)| {
                let worn = (durability != 0)
                    .then(|| armour_durability(stack, durability == 1, warn))
                    .flatten();
                // In the editor an empty armour slot says what it could.
                let sample = (durability != 0 && stack.is_empty() && mark < 4).then(|| {
                    (
                        if durability == 1 { "363" } else { "100%" }.to_owned(),
                        false,
                    )
                });
                let (words, low) = worn.or(sample).unwrap_or_default();
                Shown {
                    stack: (!stack.is_empty()).then_some(stack),
                    mark,
                    count: total.filter(|_| !stack.is_empty()).map(|n| n.to_string()),
                    words,
                    colour: if low { warn_colour } else { text },
                }
            })
            .collect();
        if shown.is_empty() {
            return None;
        }
        let horizontal = value(ARMOUR_LAYOUT) == 1;
        let widths: Vec<f32> = shown.iter().map(|s| p.width(&s.words)).collect();
        let widest = widths.iter().copied().fold(0.0, f32::max);
        let any_words = widest > 0.0;
        let n = shown.len() as f32;
        // Vertical: a row a slot, the words beside; horizontal: a column a slot, as wide
        // as its words, the words under.
        let columns: Vec<f32> = widths.iter().map(|w| w.max(SLOT)).collect();
        let column_gap = if any_words { COLUMN_GAP } else { SLOT_GAP };
        let inner = if horizontal {
            let words_h = if any_words {
                WORDS_GAP + GLYPH_HEIGHT
            } else {
                0.0
            };
            [
                columns.iter().sum::<f32>() + (n - 1.0) * column_gap,
                SLOT + words_h,
            ]
        } else {
            let words_w = if any_words { WORDS_GAP + widest } else { 0.0 };
            [SLOT + words_w, n * (SLOT + SLOT_GAP) - SLOT_GAP]
        };
        let size = [inner[0] + 2.0 * PAD_X, inner[1] + 2.0 * PAD_Y];
        if value(0) != 0 {
            p.ground(0.0, 0.0, size[0], size[1]);
        }
        let shadow = value(1) != 0;
        let (mut x, mut y) = (PAD_X, PAD_Y);
        for ((s, w), column) in shown.iter().zip(&widths).zip(&columns) {
            let (ix, iy, wx, wy) = if horizontal {
                let ix = x + ((column - SLOT) / 2.0).floor();
                let wx = x + ((column - w) / 2.0).floor();
                (ix, y, wx, y + SLOT + WORDS_GAP)
            } else {
                (
                    x,
                    y,
                    x + SLOT + WORDS_GAP,
                    y + ((SLOT - GLYPH_HEIGHT) / 2.0).floor(),
                )
            };
            match s.stack {
                Some(stack) => p.item(stack, ix, iy, s.count.as_deref()),
                None => p.sprite(
                    HudSprite::EmptySlot(s.mark),
                    ix,
                    iy,
                    SLOT,
                    SLOT,
                    0xFFFF_FFFF,
                ),
            }
            if !s.words.is_empty() {
                p.text(format_args!("{}", s.words), wx, wy, s.colour, shadow);
            }
            if horizontal {
                x += column + column_gap;
            } else {
                y += SLOT + SLOT_GAP;
            }
        }
        Some(size)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::module::GROUND;

    use ruthenium_sim::item::Components;
    use ruthenium_ui::hud::HudExtras;

    use super::*;
    use crate::module::tests::Sixes;
    use crate::module::{Equipment, KeyNames, MODULES, by_id};

    fn defaults(id: &str) -> Vec<usize> {
        MODULES[by_id(id).unwrap()]
            .settings()
            .iter()
            .map(|s| s.default)
            .collect()
    }

    fn draw(id: &str, cx: &HudCtx<'_>, values: &[usize]) -> (Option<[f32; 2]>, HudExtras) {
        let mut out = HudExtras::new();
        let size = MODULES[by_id(id).unwrap()].draw(
            cx,
            values,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        (size, out)
    }

    /// The sprites drawn, with where (x, y, w, h) and in what.
    fn sprites(out: &HudExtras) -> Vec<(HudSprite, [f32; 4], u32)> {
        out.quads()
            .iter()
            .filter_map(|q| {
                let [x0, y0, x1, y1] = q.rect;
                Some((out.sprite_of(q)?, [x0, y0, x1 - x0, y1 - y0], q.color))
            })
            .collect()
    }

    fn texts(out: &HudExtras) -> Vec<(&str, f32, f32, u32)> {
        out.texts()
            .iter()
            .map(|t| (t.text.as_str(), t.x, t.y, t.color))
            .collect()
    }

    fn effect(id: i32, amplifier: i32, duration: i32) -> HudEffect {
        HudEffect {
            id,
            amplifier,
            duration,
            ambient: false,
            show_icon: true,
        }
    }

    #[test]
    fn time_left_is_written_as_the_inventory_writes_it() {
        assert_eq!(effects_duration(1800, 20.0), "01:30");
        assert_eq!(effects_duration(150, 20.0), "00:07");
        assert_eq!(effects_duration(19, 20.0), "00:00");
        assert_eq!(effects_duration(0, 20.0), "00:00");
        assert_eq!(effects_duration(72_000, 20.0), "01:00:00");
        assert_eq!(effects_duration(20 * 36_125, 20.0), "10:02:05");
        assert_eq!(effects_duration(-1, 20.0), "\u{221E}");
        // In the game's language (`effect.duration.infinite`).
        let lang = [("effect.duration.infinite".to_owned(), "forever".to_owned())];
        ruthenium_ui::lang::set(Some(std::sync::Arc::new(lang.into_iter().collect())));
        let words = effects_duration(-1, 20.0);
        ruthenium_ui::lang::set(None);
        assert_eq!(words, "forever");
        // At another tick rate the seconds are its ticks.
        assert_eq!(effects_duration(200, 10.0), "00:20");
        assert_eq!(effects_duration(200, 0.0), "03:20");
    }

    #[test]
    fn effects_are_listed_with_icon_name_and_time_in_the_inventorys_order() {
        let names = KeyNames::default();
        let list = [
            StatusEffect {
                effect: effect(0, 1, 1800),
                name: "Speed II",
            },
            StatusEffect {
                effect: effect(15, 0, -1),
                name: "Night Vision",
            },
            StatusEffect {
                effect: HudEffect {
                    show_icon: false,
                    ..effect(5, 0, 100)
                },
                name: "Strength",
            },
            StatusEffect {
                effect: effect(18, 0, 150),
                name: "Poison",
            },
        ];
        let cx = HudCtx {
            effects: &list,
            ..HudCtx::empty(&names)
        };
        let values = defaults("potion_effects");
        let (size, out) = draw("potion_effects", &cx, &values);
        // The one whose icon the server hides is left out; the shortest first, the one
        // without an end last (`compareTo`).
        let icons: Vec<HudSprite> = sprites(&out).iter().map(|s| s.0).collect();
        assert_eq!(
            icons,
            [
                HudSprite::Effect(18),
                HudSprite::Effect(0),
                HudSprite::Effect(15)
            ]
        );
        // Three rows of an icon 18 square, two apart, on a ground three and two units
        // larger each way; the words beside the icon, four units on, their tops at its
        // top (as the inventory's, `EffectsInInventory.java:110`).
        let wide = 18.0 + 4.0 + 6.0 * "Night Vision".len() as f32;
        assert_eq!(size, Some([wide + 6.0, 3.0 * 20.0 - 2.0 + 4.0]));
        assert_eq!(out.quads()[0].rect, [0.0, 0.0, wide + 6.0, 62.0]);
        assert_eq!(out.quads()[0].color, GROUND);
        let s = sprites(&out);
        assert_eq!(s[1].1, [3.0, 22.0, 18.0, 18.0]);
        // The ending one blinks: drawn fainter (at 150 ticks: `Hud.java:518`).
        assert!(s[0].2 >> 24 < 0xFF, "{:X}", s[0].2);
        assert_eq!(s[1].2, 0xFFFF_FFFF);
        let said = texts(&out);
        assert_eq!(
            said,
            [
                ("Poison", 25.0, 2.0, 0xFFFF_FFFF),
                ("00:07", 25.0, 11.0, TIME_GREY),
                ("Speed II", 25.0, 22.0, 0xFFFF_FFFF),
                ("01:30", 25.0, 31.0, TIME_GREY),
                ("Night Vision", 25.0, 42.0, 0xFFFF_FFFF),
                ("\u{221E}", 25.0, 51.0, TIME_GREY),
            ]
        );
        assert!(out.effects_hide_vanilla);
        // Without blinking, with the hidden one, by name, in a row, names alone.
        let mut v = values.clone();
        v[EFFECTS_BLINK] = 0;
        v[EFFECTS_HIDDEN] = 1;
        v[EFFECTS_SORT] = 2;
        v[EFFECTS_LAYOUT] = 1;
        v[EFFECTS_TIME] = 0;
        let (size, out) = draw("potion_effects", &cx, &v);
        assert!(out.effects_hide_vanilla);
        let s = sprites(&out);
        assert!(s.iter().all(|s| s.2 == 0xFFFF_FFFF));
        let said: Vec<&str> = texts(&out).iter().map(|t| t.0).collect();
        assert_eq!(said, ["Night Vision", "Poison", "Speed II", "Strength"]);
        // Side by side, six apart; the name in the middle of the icon's height.
        let widths: Vec<f32> = said.iter().map(|n| 22.0 + 6.0 * n.len() as f32).collect();
        assert_eq!(s[1].1[0], 3.0 + widths[0] + 6.0);
        assert_eq!(texts(&out)[0].2, 2.0 + 5.0);
        let row = widths.iter().sum::<f32>() + 3.0 * 6.0;
        assert_eq!(size, Some([row + 6.0, 18.0 + 4.0]));
        // By the time left, without icons: the nearest end first, as words alone.
        let mut v = values.clone();
        v[EFFECTS_SORT] = 1;
        v[EFFECTS_ICON] = 0;
        v[EFFECTS_HIDDEN] = 1;
        let (size, out) = draw("potion_effects", &cx, &v);
        assert!(sprites(&out).is_empty());
        let said: Vec<(&str, f32, f32)> = texts(&out).iter().map(|t| (t.0, t.1, t.2)).collect();
        assert_eq!(said[0], ("Strength", 3.0, 2.0));
        assert_eq!(said[1], ("00:05", 3.0, 11.0));
        assert_eq!(said[2], ("Poison", 3.0, 21.0));
        assert_eq!(said[7].0, "\u{221E}");
        assert_eq!(size.unwrap()[1], 4.0 * 19.0 - 2.0 + 4.0);
    }

    #[test]
    fn without_effects_nothing_shows_but_in_the_editor() {
        let names = KeyNames::default();
        let values = defaults("potion_effects");
        let none = HudCtx::empty(&names);
        let (size, out) = draw("potion_effects", &none, &values);
        assert!(size.is_none() && out.is_empty());
        let preview = HudCtx {
            preview: true,
            ..none
        };
        let (size, out) = draw("potion_effects", &preview, &values);
        assert!(size.is_some());
        assert_eq!(sprites(&out).len(), 3);
        // Only hidden effects: nothing, out of the editor.
        let hidden = [StatusEffect {
            effect: HudEffect {
                show_icon: false,
                ..effect(3, 0, 60)
            },
            name: "Haste",
        }];
        let cx = HudCtx {
            effects: &hidden,
            ..none
        };
        assert!(draw("potion_effects", &cx, &values).0.is_none());
    }

    fn worn(identity: u64, item: i32, count: i32, max: Option<i32>, damage: i32) -> Stack {
        Stack {
            identity,
            item,
            count,
            c: Arc::new(Components {
                name: "minecraft:test",
                max_damage: max,
                damage: max.map(|_| damage),
                ..Components::default()
            }),
            ..Stack::empty()
        }
    }

    #[test]
    fn armour_status_draws_what_is_worn_and_held_with_what_is_left_of_it() {
        let names = KeyNames::default();
        let empty = Stack::empty();
        let helmet = worn(1, 10, 1, Some(363), 0);
        let boots = worn(2, 11, 1, Some(429), 400);
        let sword = worn(3, 12, 1, Some(1561), 780);
        let blocks = worn(4, 13, 32, None, 0);
        let cx = HudCtx {
            equipment: Some(Equipment {
                armour: [&helmet, &empty, &empty, &boots],
                hands: [&sword, &blocks],
                held_counts: [1, 200],
            }),
            ..HudCtx::empty(&names)
        };
        let values = defaults("armour_status");
        let (size, out) = draw("armour_status", &cx, &values);
        // The empty slots are left out: a row for each of the others, 18 apart.
        let items: Vec<(i32, f32, f32, f32)> = out
            .items()
            .iter()
            .map(|i| (i.stack.item, i.x, i.y, i.scale))
            .collect();
        assert_eq!(
            items,
            [
                (10, 3.0, 2.0, 1.0),
                (11, 3.0, 20.0, 1.0),
                (12, 3.0, 38.0, 1.0),
                (13, 3.0, 56.0, 1.0),
            ]
        );
        // What is left of each, beside it in the middle of its height; the boots, below
        // a tenth, in the warning colour. The blocks' own count over them.
        let said = texts(&out);
        assert_eq!(said[0], ("363", 22.0, 6.0, 0xFFFF_FFFF));
        assert_eq!(said[1], ("29", 22.0, 24.0, 0xFFFF_5555));
        assert_eq!(said[2], ("781", 22.0, 42.0, 0xFFFF_FFFF));
        assert_eq!(said[3], ("32", 3.0 + 17.0 - 12.0, 56.0 + 9.0, 0xFFFF_FFFF));
        assert_eq!(said.len(), 4);
        assert_eq!(
            size,
            Some([16.0 + 3.0 + 18.0 + 6.0, 4.0 * 18.0 - 2.0 + 4.0])
        );
        // The bars of the worn ones (`itemBar`): no ground by default.
        let bars: Vec<[f32; 4]> = out.quads().iter().map(|q| q.rect).collect();
        assert_eq!(bars.len(), 4);
        assert_eq!(bars[0], [5.0, 33.0, 18.0, 35.0]);
        // 13 - 400 * 13 / 429, rounded: 1 unit, near red.
        assert_eq!(bars[1], [5.0, 33.0, 6.0, 34.0]);
        assert_eq!(
            Some((1, out.quads()[1].color)),
            ruthenium_ui::hud::item_bar(&boots)
        );
        assert_eq!(out.quads()[1].color, 0xFFFF_2200);

        // In percent, in a row, on a ground, the hands with the inventory's counts; the
        // armour left out.
        let mut v = values.clone();
        v[0] = 1;
        v[ARMOUR_LAYOUT] = 1;
        v[ARMOUR_WORN] = 0;
        v[ARMOUR_DURABILITY] = 2;
        v[ARMOUR_COUNT] = 1;
        let (size, out) = draw("armour_status", &cx, &v);
        let said = texts(&out);
        // The sword's 781 of 1561: 50%, under it in the middle of its column; the
        // blocks counted in all (the sword's one is no count over it).
        // (The sword's column is as wide as "50%", 18: the sword a unit in.)
        assert_eq!(said[0], ("1", 4.0 + 17.0 - 6.0, 2.0 + 9.0, 0xFFFF_FFFF));
        assert_eq!(said[1], ("50%", 3.0, 2.0 + 16.0 + 3.0, 0xFFFF_FFFF));
        assert_eq!(said[2].0, "200");
        assert_eq!(out.items()[1].x, 3.0 + 18.0 + 5.0);
        assert_eq!(
            size,
            Some([18.0 + 5.0 + 16.0 + 6.0, 16.0 + 3.0 + 8.0 + 4.0])
        );
        assert_eq!(out.quads()[0].color, GROUND);
        // The bar alone: no words but counts.
        let mut v = values.clone();
        v[ARMOUR_DURABILITY] = 0;
        let (size, out) = draw("armour_status", &cx, &v);
        assert_eq!(texts(&out).len(), 1);
        assert_eq!(size.unwrap()[0], 16.0 + 6.0);
    }

    #[test]
    fn durability_in_words_and_its_warning() {
        let s = |max, damage| worn(1, 1, 1, Some(max), damage);
        assert_eq!(
            armour_durability(&s(100, 0), false, 10),
            Some(("100%".into(), false))
        );
        assert_eq!(
            armour_durability(&s(100, 91), false, 10),
            Some(("9%".into(), true))
        );
        assert_eq!(
            armour_durability(&s(100, 90), true, 10),
            Some(("10".into(), false))
        );
        // Anything left is at least a hundredth.
        assert_eq!(
            armour_durability(&s(1561, 1560), false, 0),
            Some(("1%".into(), false))
        );
        assert_eq!(armour_durability(&worn(1, 1, 5, None, 0), true, 10), None);
        let unbreakable = Stack {
            c: Arc::new(Components {
                unbreakable: true,
                ..(*s(100, 5).c).clone()
            }),
            ..s(100, 5)
        };
        assert_eq!(armour_durability(&unbreakable, true, 10), None);
    }

    #[test]
    fn armour_status_shows_the_empty_slots_in_the_editor() {
        let names = KeyNames::default();
        let values = defaults("armour_status");
        assert!(
            draw("armour_status", &HudCtx::empty(&names), &values)
                .0
                .is_none()
        );
        let empty = Stack::empty();
        let bare = HudCtx {
            equipment: Some(Equipment {
                armour: [&empty; 4],
                hands: [&empty; 2],
                held_counts: [0; 2],
            }),
            ..HudCtx::empty(&names)
        };
        assert!(draw("armour_status", &bare, &values).0.is_none());
        let (size, out) = draw(
            "armour_status",
            &HudCtx {
                preview: true,
                ..bare
            },
            &values,
        );
        assert!(size.is_some() && out.items().is_empty());
        let marks: Vec<HudSprite> = sprites(&out).iter().map(|s| s.0).collect();
        assert_eq!(marks, (0..6).map(HudSprite::EmptySlot).collect::<Vec<_>>());
        assert_eq!(texts(&out)[0].0, "363");
    }
}
