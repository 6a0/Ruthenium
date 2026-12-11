//! Combat status modules: active item cooldowns and modern PvP kit consumable counts.

use crate::module::SPACE_STYLE;
use std::sync::OnceLock;

use ruthenium_sim::hud::{KIT_COUNT, icon_stack};
use ruthenium_sim::item::Stack;
use ruthenium_ui::hud::HudSprite;
use ruthenium_ui::modern::Symbol;

use super::{BACKGROUND, COLOUR, LINE_SETTINGS, PAD_X, PAD_Y, SHADOW, colour};
use crate::module::{Category, GLYPH_HEIGHT, HudCtx, HudModule, Kind, Painter, Policy, SettingDef};
use crate::place::{Anchor, Placement};

/// An item slot's side and the room around it (matching `ArmourStatus`).
const SLOT: f32 = 16.0;
const SLOT_GAP: f32 = 2.0;
const COLUMN_GAP: f32 = 5.0;
const WORDS_GAP: f32 = 3.0;

/// Cooldown progress bar dimensions and track colour.
const BAR_H: f32 = 2.0;
const BAR_GAP: f32 = 2.0;
const BAR_MIN_W: f32 = 24.0;
const BAR_TRACK: u32 = 0x9000_0000;

/// Format remaining seconds according to the `decimals` ("Tenths") setting.
fn format_seconds(secs: f32, decimals: bool) -> String {
    if decimals {
        format!("{secs:.1}s")
    } else {
        format!("{:.0}s", secs.ceil())
    }
}

/// Short readable label from a cooldown group id when no item stack is available.
fn short_group_label(group: &str) -> String {
    let raw = group.split_once(':').map_or(group, |(_, path)| path);
    let mut out = String::with_capacity(raw.len());
    let mut cap = true;
    for ch in raw.chars() {
        if ch == '_' || ch == '-' || ch == '/' {
            out.push(' ');
            cap = true;
        } else if cap {
            for upper in ch.to_uppercase() {
                out.push(upper);
            }
            cap = false;
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() { "?".to_owned() } else { out }
}

#[derive(Debug)]
pub(crate) struct ItemCooldowns;

/// Its settings past the first three, in order.
const COOLDOWN_LAYOUT: usize = LINE_SETTINGS;
const COOLDOWN_BAR: usize = LINE_SETTINGS + 1;
const COOLDOWN_DECIMALS: usize = LINE_SETTINGS + 2;

/// Cached sample stacks for the HUD editor preview.
fn cooldown_preview_stacks() -> &'static [Stack; 2] {
    static STACKS: OnceLock<[Stack; 2]> = OnceLock::new();
    STACKS.get_or_init(|| {
        [
            icon_stack("minecraft:shield"),
            icon_stack("minecraft:ender_pearl"),
        ]
    })
}

struct CooldownRow<'a> {
    stack: Option<&'a Stack>,
    words: String,
    fraction: f32,
}

impl HudModule for ItemCooldowns {
    fn id(&self) -> &'static str {
        "item_cooldowns"
    }
    fn category(&self) -> Category {
        Category::Status
    }
    fn policy(&self) -> Policy {
        Policy::Safe
    }
    fn symbol(&self) -> Symbol {
        Symbol::Cooldown
    }
    fn name(&self) -> &'static str {
        "Item Cooldowns"
    }
    fn about(&self) -> &'static str {
        "Active item cooldowns with time left"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Left, 4.0, 48.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 3 + 1] = [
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
                "bar",
                "Progress Bar",
                "A bar showing the fraction of the cooldown left",
                true,
            ),
            SettingDef::switch(
                "decimals",
                "Tenths",
                "Show time left to a tenth of a second",
                true,
            ),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let value = |i: usize| values.get(i).copied().unwrap_or(0);
        let horizontal = value(COOLDOWN_LAYOUT) == 1;
        let show_bar = value(COOLDOWN_BAR) != 0;
        let decimals = value(COOLDOWN_DECIMALS) != 0;
        let tick_rate = cx.tick_rate.max(1.0);

        let mut rows: Vec<CooldownRow<'_>> = cx
            .cooldowns
            .iter()
            .filter_map(|entry| {
                let remaining = (entry.cooldown.left - cx.partial_tick).max(0.0);
                if remaining <= 0.0 {
                    return None;
                }
                let secs = remaining / tick_rate;
                let time = format_seconds(secs, decimals);
                let frac = entry.cooldown.percent(cx.partial_tick);
                let fraction = if frac.is_finite() {
                    frac.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let (stack, words) = if entry.stack.is_empty() {
                    (None, format!("{} {time}", short_group_label(&entry.group)))
                } else {
                    (Some(&entry.stack), time)
                };
                Some(CooldownRow {
                    stack,
                    words,
                    fraction,
                })
            })
            .collect();

        if rows.is_empty() && cx.preview {
            let preview = cooldown_preview_stacks();
            const SAMPLES: [(f32, f32); 2] = [(4.2, 0.84), (0.7, 0.70)];
            for (stack, (secs, fraction)) in preview.iter().zip(SAMPLES) {
                rows.push(CooldownRow {
                    stack: (!stack.is_empty()).then_some(stack),
                    words: format_seconds(secs, decimals),
                    fraction,
                });
            }
        }
        if rows.is_empty() {
            return None;
        }

        let text_widths: Vec<f32> = rows.iter().map(|r| p.width(&r.words)).collect();
        let content_widths: Vec<f32> = text_widths
            .iter()
            .map(|&w| if show_bar { w.max(BAR_MIN_W) } else { w })
            .collect();
        let n = rows.len() as f32;

        let columns: Vec<f32> = content_widths.iter().map(|&w| w.max(SLOT)).collect();
        let inner = if horizontal {
            let bar_extra = if show_bar { BAR_GAP + BAR_H } else { 0.0 };
            [
                columns.iter().sum::<f32>() + (n - 1.0) * COLUMN_GAP,
                SLOT + WORDS_GAP + GLYPH_HEIGHT + bar_extra,
            ]
        } else {
            let widest = content_widths.iter().copied().fold(0.0, f32::max);
            [SLOT + WORDS_GAP + widest, n * (SLOT + SLOT_GAP) - SLOT_GAP]
        };
        let size = [inner[0] + 2.0 * PAD_X, inner[1] + 2.0 * PAD_Y];
        if value(0) != 0 {
            p.ground(0.0, 0.0, size[0], size[1]);
        }
        let shadow = value(1) != 0;
        let text_colour = colour(values, 2);

        let (mut x, mut y) = (PAD_X, PAD_Y);
        for ((row, &tw), (&cw, &col)) in rows
            .iter()
            .zip(&text_widths)
            .zip(content_widths.iter().zip(&columns))
        {
            let (ix, iy, tx, ty, bx, by, bw) = if horizontal {
                let ix = x + ((col - SLOT) / 2.0).floor();
                let tx = x + ((col - tw) / 2.0).floor();
                let ty = y + SLOT + WORDS_GAP;
                let by = ty + GLYPH_HEIGHT + BAR_GAP;
                (ix, y, tx, ty, x, by, col)
            } else {
                let tx = x + SLOT + WORDS_GAP;
                let block_h = if show_bar {
                    GLYPH_HEIGHT + BAR_GAP + BAR_H
                } else {
                    GLYPH_HEIGHT
                };
                let ty = y + ((SLOT - block_h) / 2.0).floor();
                let by = ty + GLYPH_HEIGHT + BAR_GAP;
                (x, y, tx, ty, tx, by, cw)
            };

            match row.stack {
                Some(stack) => p.item(stack, ix, iy, Some("")),
                None => p.sprite(HudSprite::EmptySlot(5), ix, iy, SLOT, SLOT, 0xCCFF_FFFF),
            }
            p.text(format_args!("{}", row.words), tx, ty, text_colour, shadow);
            if show_bar {
                p.slab(bx, by, bw, BAR_H, BAR_TRACK);
                let fill_w = (bw * row.fraction).clamp(0.0, bw);
                if fill_w > 0.0 {
                    p.slab(bx, by, fill_w, BAR_H, text_colour);
                }
            }

            if horizontal {
                x += col + COLUMN_GAP;
            } else {
                y += SLOT + SLOT_GAP;
            }
        }
        Some(size)
    }
}

#[derive(Debug)]
pub(crate) struct KitCounter;

/// Its settings past the first three, in order.
const KIT_LAYOUT: usize = LINE_SETTINGS;
const KIT_PRESET: usize = LINE_SETTINGS + 1;
const KIT_HIDE_ZERO: usize = LINE_SETTINGS + 2;
const KIT_WARN_BELOW: usize = LINE_SETTINGS + 3;
const KIT_WARN_COLOUR: usize = LINE_SETTINGS + 4;

const KIT_WARN_SLIDER: Kind = Kind::Slider {
    min: 0,
    max: 16,
    step: 1,
    suffix: "",
};

/// Indices into [`ruthenium_sim::hud::KIT_ITEMS`] for each PvP preset.
const PRESET_ALL: [usize; KIT_COUNT] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const PRESET_CRYSTAL: [usize; 8] = [0, 5, 6, 7, 8, 9, 4, 2];
const PRESET_NETHPOT: [usize; 5] = [0, 1, 2, 5, 4];
const PRESET_MACE: [usize; 5] = [0, 10, 5, 2, 11];
const PRESET_UHC: [usize; 4] = [2, 3, 5, 11];

fn preset_indices(preset: usize) -> &'static [usize] {
    match preset {
        1 => &PRESET_CRYSTAL,
        2 => &PRESET_NETHPOT,
        3 => &PRESET_MACE,
        4 => &PRESET_UHC,
        _ => &PRESET_ALL,
    }
}

/// Cached sample stacks for the HUD editor preview: Totem, Pearl, Gapple.
fn kit_preview_stacks() -> &'static [Stack; 3] {
    static STACKS: OnceLock<[Stack; 3]> = OnceLock::new();
    STACKS.get_or_init(|| {
        [
            icon_stack("minecraft:totem_of_undying"),
            icon_stack("minecraft:ender_pearl"),
            icon_stack("minecraft:golden_apple"),
        ]
    })
}

struct KitEntry<'a> {
    stack: Option<&'a Stack>,
    words: String,
    colour: u32,
}

impl HudModule for KitCounter {
    fn id(&self) -> &'static str {
        "kit_counter"
    }
    fn category(&self) -> Category {
        Category::Status
    }
    fn policy(&self) -> Policy {
        Policy::Safe
    }
    fn symbol(&self) -> Symbol {
        Symbol::Kit
    }
    fn name(&self) -> &'static str {
        "Kit Counter"
    }
    fn about(&self) -> &'static str {
        "Counts of modern PvP consumables across your inventory"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopRight, -4.0, 4.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 5 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "layout",
                "Layout",
                "",
                &[("horizontal", "Horizontal"), ("vertical", "Vertical")],
            ),
            SettingDef::choice(
                "preset",
                "Preset",
                "Which PvP consumables to count",
                &[
                    ("all", "All Held"),
                    ("crystal", "Crystal"),
                    ("nethpot", "NethPot"),
                    ("mace", "Mace"),
                    ("uhc", "UHC"),
                ],
            ),
            SettingDef::switch(
                "hide_zero",
                "Hide Empty",
                "Only show items you have at least one of",
                true,
            ),
            SettingDef {
                key: "warn_below",
                label: "Warn Below",
                detail: "Highlight low consumable counts",
                kind: KIT_WARN_SLIDER,
                default: 2,
            },
            SettingDef::colour("warn_color", "Warning Colour", "", 0xFFFF_5555),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let value = |i: usize| values.get(i).copied().unwrap_or(0);
        let horizontal = value(KIT_LAYOUT) == 0;
        let preset = value(KIT_PRESET);
        let hide_zero = value(KIT_HIDE_ZERO) != 0;
        let warn_below = match KIT_WARN_SLIDER {
            Kind::Slider { min, step, .. } => min + value(KIT_WARN_BELOW) as i32 * step,
            _ => 0,
        };
        let text_colour = colour(values, 2);
        let warn_colour = value(KIT_WARN_COLOUR) as u32;

        let pick_colour = |count: i32| {
            if warn_below > 0 && count <= warn_below {
                warn_colour
            } else {
                text_colour
            }
        };

        let mut shown: Vec<KitEntry<'_>> = Vec::new();
        if let Some(kit) = cx.kit {
            let skip_zero = hide_zero || preset == 0;
            for &idx in preset_indices(preset) {
                let Some(slot) = kit.get(idx) else {
                    continue;
                };
                if skip_zero && slot.count <= 0 {
                    continue;
                }
                shown.push(KitEntry {
                    stack: (!slot.stack.is_empty()).then_some(&slot.stack),
                    words: slot.count.to_string(),
                    colour: pick_colour(slot.count),
                });
            }
        }

        if shown.is_empty() && cx.preview {
            let preview = kit_preview_stacks();
            const SAMPLES: [i32; 3] = [4, 16, 32];
            for (stack, count) in preview.iter().zip(SAMPLES) {
                shown.push(KitEntry {
                    stack: (!stack.is_empty()).then_some(stack),
                    words: count.to_string(),
                    colour: pick_colour(count),
                });
            }
        }
        if shown.is_empty() {
            return None;
        }

        let widths: Vec<f32> = shown.iter().map(|s| p.width(&s.words)).collect();
        let widest = widths.iter().copied().fold(0.0, f32::max);
        let columns: Vec<f32> = widths.iter().map(|&w| w.max(SLOT)).collect();
        let n = shown.len() as f32;

        let inner = if horizontal {
            [
                columns.iter().sum::<f32>() + (n - 1.0) * COLUMN_GAP,
                SLOT + WORDS_GAP + GLYPH_HEIGHT,
            ]
        } else {
            [SLOT + WORDS_GAP + widest, n * (SLOT + SLOT_GAP) - SLOT_GAP]
        };
        let size = [inner[0] + 2.0 * PAD_X, inner[1] + 2.0 * PAD_Y];
        if value(0) != 0 {
            p.ground(0.0, 0.0, size[0], size[1]);
        }
        let shadow = value(1) != 0;

        let (mut x, mut y) = (PAD_X, PAD_Y);
        for ((entry, &w), &col) in shown.iter().zip(&widths).zip(&columns) {
            let (ix, iy, wx, wy) = if horizontal {
                let ix = x + ((col - SLOT) / 2.0).floor();
                let wx = x + ((col - w) / 2.0).floor();
                (ix, y, wx, y + SLOT + WORDS_GAP)
            } else {
                (
                    x,
                    y,
                    x + SLOT + WORDS_GAP,
                    y + ((SLOT - GLYPH_HEIGHT) / 2.0).floor(),
                )
            };

            match entry.stack {
                Some(stack) => p.item(stack, ix, iy, Some("")),
                None => p.sprite(HudSprite::EmptySlot(4), ix, iy, SLOT, SLOT, 0xFFFF_FFFF),
            }
            p.text(
                format_args!("{}", entry.words),
                wx,
                wy,
                entry.colour,
                shadow,
            );

            if horizontal {
                x += col + COLUMN_GAP;
            } else {
                y += SLOT + SLOT_GAP;
            }
        }
        Some(size)
    }
}

#[cfg(test)]
mod tests {
    use ruthenium_sim::hud::{ActiveCooldown, Cooldown, KIT_ITEMS, KitCount};
    use ruthenium_ui::hud::HudExtras;

    use super::*;
    use crate::module::KeyNames;
    use crate::module::tests::Sixes;

    fn defaults(m: &dyn HudModule) -> Vec<usize> {
        m.settings().iter().map(|s| s.default).collect()
    }

    fn draw_mod(
        m: &dyn HudModule,
        cx: &HudCtx<'_>,
        values: &[usize],
    ) -> (Option<[f32; 2]>, HudExtras) {
        let mut out = HudExtras::new();
        let size = m.draw(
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

    fn visible_texts(out: &HudExtras) -> Vec<(&str, f32, f32, u32)> {
        out.texts()
            .iter()
            .filter(|t| !t.text.is_empty())
            .map(|t| (t.text.as_str(), t.x, t.y, t.color))
            .collect()
    }

    fn sprites(out: &HudExtras) -> Vec<HudSprite> {
        out.quads()
            .iter()
            .filter_map(|q| out.sprite_of(q))
            .collect()
    }

    #[test]
    fn metadata_and_setting_defaults_are_valid() {
        for m in [
            &ItemCooldowns as &dyn HudModule,
            &KitCounter as &dyn HudModule,
        ] {
            assert_eq!(m.category(), Category::Status);
            assert_eq!(m.policy(), Policy::Safe);
            assert!(
                m.id().chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{}",
                m.id()
            );
            let settings = m.settings();
            for (j, s) in settings.iter().enumerate() {
                assert!(s.default < s.kind.values(), "{}.{}", m.id(), s.key);
                assert!(
                    !["enabled", "place"].contains(&s.key)
                        && settings[..j].iter().all(|o| o.key != s.key),
                    "{}.{}",
                    m.id(),
                    s.key
                );
            }
        }
    }

    #[test]
    fn preset_indices_match_kit_items_table() {
        let labels =
            |indices: &[usize]| -> Vec<&str> { indices.iter().map(|&i| KIT_ITEMS[i].1).collect() };
        assert_eq!(
            labels(&PRESET_CRYSTAL),
            vec![
                "Totem",
                "Pearl",
                "Crystal",
                "Anchor",
                "Glowstone",
                "Obsidian",
                "XP",
                "Gapple"
            ]
        );
        assert_eq!(
            labels(&PRESET_NETHPOT),
            vec!["Totem", "Splash Pot", "Gapple", "Pearl", "XP"]
        );
        assert_eq!(
            labels(&PRESET_MACE),
            vec!["Totem", "Wind Charge", "Pearl", "Gapple", "Arrows"]
        );
        assert_eq!(
            labels(&PRESET_UHC),
            vec!["Gapple", "EGapple", "Pearl", "Arrows"]
        );
    }

    #[test]
    fn item_cooldowns_empty_and_preview() {
        let names = KeyNames::default();
        let values = defaults(&ItemCooldowns);

        let empty = HudCtx::empty(&names);
        let (size, out) = draw_mod(&ItemCooldowns, &empty, &values);
        assert!(size.is_none() && out.is_empty());

        let preview = HudCtx {
            preview: true,
            ..empty
        };
        let (size, out) = draw_mod(&ItemCooldowns, &preview, &values);
        assert!(size.is_some());
        assert_eq!(out.items().len(), 2);
        let labels: Vec<&str> = visible_texts(&out).iter().map(|t| t.0).collect();
        assert_eq!(labels, vec!["4.2s", "0.7s"]);
        // Background + 2 * (track + fill) = 5 quads.
        assert_eq!(out.quads().len(), 5);
    }

    #[test]
    fn item_cooldowns_renders_vertical_horizontal_bar_decimals_and_fallback() {
        let names = KeyNames::default();
        let entries = [
            ActiveCooldown {
                group: "minecraft:ender_pearl".to_owned(),
                stack: icon_stack("minecraft:ender_pearl"),
                cooldown: Cooldown {
                    left: 15.0,
                    of: 20.0,
                },
            },
            ActiveCooldown {
                group: "custom:dash_boost".to_owned(),
                stack: Stack::empty(),
                cooldown: Cooldown {
                    left: 85.0,
                    of: 100.0,
                },
            },
            // Already expired after partial_tick (0.5 >= 0.5) -> filtered out.
            ActiveCooldown {
                group: "minecraft:wind_charge".to_owned(),
                stack: icon_stack("minecraft:wind_charge"),
                cooldown: Cooldown {
                    left: 0.5,
                    of: 10.0,
                },
            },
        ];
        let cx = HudCtx {
            cooldowns: &entries,
            tick_rate: 20.0,
            partial_tick: 0.5,
            ..HudCtx::empty(&names)
        };

        // Default: vertical, bar on, tenths on.
        // 14.5 / 20 = 0.725 -> "0.7s"; 84.5 / 20 = 4.225 -> "4.2s".
        let values = defaults(&ItemCooldowns);
        let (size, out) = draw_mod(&ItemCooldowns, &cx, &values);
        assert!(size.is_some());
        assert_eq!(out.items().len(), 1);
        assert_eq!(sprites(&out), vec![HudSprite::EmptySlot(5)]);
        let texts = visible_texts(&out);
        assert_eq!(texts.len(), 2);
        assert_eq!(texts[0].0, "0.7s");
        assert_eq!(texts[1].0, "Dash Boost 4.2s");
        // Vertical rows are SLOT + SLOT_GAP = 18 apart.
        assert_eq!(texts[1].2 - texts[0].2, SLOT + SLOT_GAP);
        // Background + (pearl track + fill) + (empty-slot sprite + dash track + fill) = 6 quads.
        assert_eq!(out.quads().len(), 6);

        // Whole seconds (decimals = false), bar off, horizontal layout, no background.
        let mut v = values.clone();
        v[0] = 0; // no background
        v[COOLDOWN_LAYOUT] = 1; // horizontal
        v[COOLDOWN_BAR] = 0; // no bar
        v[COOLDOWN_DECIMALS] = 0; // whole seconds
        let (size, out) = draw_mod(&ItemCooldowns, &cx, &v);
        assert!(size.is_some());
        let texts = visible_texts(&out);
        assert_eq!(texts[0].0, "1s");
        assert_eq!(texts[1].0, "Dash Boost 5s");
        // Both texts share the same y in horizontal mode.
        assert_eq!(texts[0].2, texts[1].2);
        assert!(texts[1].1 > texts[0].1);
        // Only the 1 EmptySlot sprite quad (no background, no bars).
        assert_eq!(out.quads().len(), 1);
    }

    #[test]
    fn kit_counter_empty_and_preview() {
        let names = KeyNames::default();
        let values = defaults(&KitCounter);

        // No kit data outside editor -> None.
        let empty = HudCtx::empty(&names);
        let (size, out) = draw_mod(&KitCounter, &empty, &values);
        assert!(size.is_none() && out.is_empty());

        // All-zero kit outside editor with default preset (All Held) -> None.
        let zero_kit: [KitCount; KIT_COUNT] = std::array::from_fn(|_| KitCount::default());
        let zero_cx = HudCtx {
            kit: Some(&zero_kit),
            ..empty
        };
        assert!(draw_mod(&KitCounter, &zero_cx, &values).0.is_none());

        // Preview shows 3 sample slots: Totem 4, Pearl 16, Gapple 32.
        let preview = HudCtx {
            preview: true,
            ..empty
        };
        let (size, out) = draw_mod(&KitCounter, &preview, &values);
        assert!(size.is_some());
        assert_eq!(out.items().len(), 3);
        let counts: Vec<&str> = visible_texts(&out).iter().map(|t| t.0).collect();
        assert_eq!(counts, vec!["4", "16", "32"]);
    }

    #[test]
    fn kit_counter_presets_hide_zero_layouts_and_warn_colour() {
        let names = KeyNames::default();
        let mut kit: [KitCount; KIT_COUNT] = std::array::from_fn(|_| KitCount::default());
        // Populate Totem (2), Splash Pot (0), Gapple (12), Pearl (1), Wind Charge (8), Arrows (32).
        let set = |kit: &mut [KitCount; KIT_COUNT], idx: usize, count: i32| {
            kit[idx] = KitCount {
                stack: icon_stack(KIT_ITEMS[idx].0),
                count,
            };
        };
        set(&mut kit, 0, 2); // Totem (<= warn_below=2 -> warn)
        set(&mut kit, 2, 12); // Gapple
        set(&mut kit, 5, 1); // Pearl (<= warn_below=2 -> warn)
        set(&mut kit, 10, 8); // Wind Charge
        set(&mut kit, 11, 32); // Arrows

        let cx = HudCtx {
            kit: Some(&kit),
            ..HudCtx::empty(&names)
        };
        let base = defaults(&KitCounter);

        // Default: horizontal, All Held, hide_zero=true, warn_below=2, warn_color=0xFFFF_5555.
        let (size, out) = draw_mod(&KitCounter, &cx, &base);
        assert!(size.is_some());
        assert_eq!(out.items().len(), 5);
        let texts = visible_texts(&out);
        let summary: Vec<(&str, u32)> = texts.iter().map(|t| (t.0, t.3)).collect();
        assert_eq!(
            summary,
            vec![
                ("2", 0xFFFF_5555),
                ("12", 0xFFFF_FFFF),
                ("1", 0xFFFF_5555),
                ("8", 0xFFFF_FFFF),
                ("32", 0xFFFF_FFFF),
            ]
        );
        // Horizontal: all counts on the same y, increasing x.
        assert!(
            texts
                .windows(2)
                .all(|w| w[0].2 == w[1].2 && w[1].1 > w[0].1)
        );

        // NethPot preset (Totem, Splash Pot, Gapple, Pearl, XP) with hide_zero=false, vertical.
        let mut v = base.clone();
        v[KIT_LAYOUT] = 1; // vertical
        v[KIT_PRESET] = 2; // nethpot
        v[KIT_HIDE_ZERO] = 0; // show empty
        let (size, out) = draw_mod(&KitCounter, &cx, &v);
        assert!(size.is_some());
        // 3 non-empty items (Totem, Gapple, Pearl) + 2 empty slots (Splash Pot, XP).
        assert_eq!(out.items().len(), 3);
        assert_eq!(
            sprites(&out),
            vec![HudSprite::EmptySlot(4), HudSprite::EmptySlot(4)]
        );
        let texts = visible_texts(&out);
        let summary: Vec<(&str, u32)> = texts.iter().map(|t| (t.0, t.3)).collect();
        assert_eq!(
            summary,
            vec![
                ("2", 0xFFFF_5555),
                ("0", 0xFFFF_5555),
                ("12", 0xFFFF_FFFF),
                ("1", 0xFFFF_5555),
                ("0", 0xFFFF_5555),
            ]
        );
        // Vertical: same x, y steps by SLOT + SLOT_GAP (18.0).
        assert!(
            texts
                .windows(2)
                .all(|w| w[0].1 == w[1].1 && w[1].2 - w[0].2 == SLOT + SLOT_GAP)
        );

        // UHC preset (Gapple, EGapple, Pearl, Arrows) with hide_zero=true, warn_below=0 (disabled).
        let mut v = base.clone();
        v[KIT_PRESET] = 4; // uhc
        v[KIT_WARN_BELOW] = 0; // disable warning
        let (_, out) = draw_mod(&KitCounter, &cx, &v);
        let summary: Vec<(&str, u32)> = visible_texts(&out).iter().map(|t| (t.0, t.3)).collect();
        assert_eq!(
            summary,
            vec![("12", 0xFFFF_FFFF), ("1", 0xFFFF_FFFF), ("32", 0xFFFF_FFFF),]
        );

        // Mace preset (Totem, Wind Charge, Pearl, Gapple, Arrows) -> all 5 held.
        let mut v = base.clone();
        v[KIT_PRESET] = 3; // mace
        let (_, out) = draw_mod(&KitCounter, &cx, &v);
        let counts: Vec<&str> = visible_texts(&out).iter().map(|t| t.0).collect();
        assert_eq!(counts, vec!["2", "8", "1", "12", "32"]);

        // Crystal preset (Totem, Pearl, Crystal, Anchor, Glowstone, Obsidian, XP, Gapple) with hide_zero=true -> Totem, Pearl, Gapple.
        let mut v = base.clone();
        v[KIT_PRESET] = 1; // crystal
        let (_, out) = draw_mod(&KitCounter, &cx, &v);
        let counts: Vec<&str> = visible_texts(&out).iter().map(|t| t.0).collect();
        assert_eq!(counts, vec!["2", "1", "12"]);
    }
}
