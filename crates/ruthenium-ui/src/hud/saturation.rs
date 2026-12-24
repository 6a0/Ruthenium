//! The Saturation module's marks on the food row (the module itself is `ruthenium-mods`'):
//! a rim over the food icons as full as the player's saturation, in the manner of
//! AppleSkin's overlay but drawn from the game's own food sprite (its outline, a resource
//! pack's as well), and what eating the food in hand would fill, flashing.
//!
//! They are drawn inside `Hud.extractFood`'s loop (`Hud.java:961-994`), each icon's
//! right after the game's, so they stand and shake with the row. Nothing here runs while
//! the module is off: the row is then the game's, bit for bit. The server sends the food
//! and the saturation (`set_health`); the exhaustion it does not, so it is not shown.

use std::cmp::Ordering;

use ruthenium_assets::Id;
use ruthenium_assets::atlas::Atlas;
use ruthenium_assets::image::alpha;
use ruthenium_sim::hud::{HudRecord, OFF_HAND};
use ruthenium_sim::item::Food;

use super::{HudLayout, HudSprites, white};

/// How the Saturation module marks the food row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaturationStyle {
    /// A rim over the food icons, as full as the saturation.
    pub rim: bool,
    /// What eating the food in hand would fill flashes on the row.
    pub held_food: bool,
    /// The rim's colour, `0xAARRGGBB`.
    pub colour: u32,
}

/// The food icon's outline: its opaque texels beside a clear one or the sprite's edge,
/// as runs along its rows, in the sprite's texels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaturationRim {
    size: [u16; 2],
    /// A row, its first texel and the one after its last.
    runs: Vec<[u16; 3]>,
}

impl SaturationRim {
    /// The outline of a sprite `width` by `height` whose texels are `opaque` or not.
    pub fn from_opaque(
        width: u32,
        height: u32,
        opaque: impl Fn(u32, u32) -> bool,
    ) -> SaturationRim {
        let (width, height) = (
            width.min(u32::from(u16::MAX)),
            height.min(u32::from(u16::MAX)),
        );
        let inside = |x: i64, y: i64| {
            x >= 0
                && y >= 0
                && x < i64::from(width)
                && y < i64::from(height)
                && opaque(x as u32, y as u32)
        };
        let rim = |x: i64, y: i64| {
            inside(x, y)
                && [(-1, 0), (1, 0), (0, -1), (0, 1)]
                    .iter()
                    .any(|(dx, dy)| !inside(x + dx, y + dy))
        };
        let mut runs = Vec::new();
        for y in 0..i64::from(height) {
            let mut start = None;
            for x in 0..=i64::from(width) {
                match (x < i64::from(width) && rim(x, y), start) {
                    (true, None) => start = Some(x),
                    (false, Some(x0)) => {
                        runs.push([y as u16, x0 as u16, x as u16]);
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        SaturationRim {
            size: [width as u16, height as u16],
            runs,
        }
    }

    /// The outline of the GUI atlas's `hud/food_empty` (the empty icon, the whole
    /// shape): its texels at least half opaque.
    pub fn from_atlas(atlas: &Atlas) -> SaturationRim {
        let id = Id::minecraft("hud/food_empty").expect("a valid path");
        let (Some(sprite), Some(level)) = (atlas.sprite(&id), atlas.levels.first()) else {
            return SaturationRim::default();
        };
        let (x0, y0) = (sprite.x + sprite.padding, sprite.y + sprite.padding);
        if x0 + sprite.width > level.width || y0 + sprite.height > level.height {
            return SaturationRim::default();
        }
        SaturationRim::from_opaque(sprite.width, sprite.height, |x, y| {
            alpha(level.get(x0 + x, y0 + y)) >= 128
        })
    }
}

/// How many ticks the flash of what eating would fill takes to come and go, and how
/// faint and how strong it gets.
const FLASH_TICKS: i32 = 20;
const FLASH_MIN: f32 = 0.2;
const FLASH_MAX: f32 = 0.85;

/// What a frame marks on the food row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SaturationPlan {
    style: SaturationStyle,
    food: i32,
    saturation: f32,
    /// The food and the saturation eating the food in hand would leave.
    after: Option<(i32, f32)>,
    /// How strongly that shows this frame.
    flash: f32,
}

/// Whether the module flashes what the food in hand would fill, which changes from frame
/// to frame; the rest of what it marks only changes with the food and the saturation.
pub fn saturation_flashes(style: SaturationStyle, h: &HudRecord) -> bool {
    style.held_food && !h.vehicle_hearts && saturation_held_food(h).is_some()
}

/// What the module marks this frame, `None` while it is off. Not while the player rides
/// something alive: its hearts take the food's place then (`Hud.java:804-809`).
pub(super) fn saturation_plan(
    style: Option<SaturationStyle>,
    h: &HudRecord,
    partial: f32,
) -> Option<SaturationPlan> {
    let style = style?;
    if h.vehicle_hearts {
        return None;
    }
    let after = if style.held_food {
        saturation_held_food(h).map(|food| saturation_after_eating(h.food, h.saturation, food))
    } else {
        None
    };
    Some(SaturationPlan {
        style,
        food: h.food,
        saturation: h.saturation,
        after,
        flash: saturation_flash(h.ticks, partial),
    })
}

/// The food the player would eat on using an item (`Minecraft.startUseItem`'s hands in
/// order): the main hand's, else the off hand's, if it is eaten (`Consumable` with
/// `FoodProperties`) and the player can eat it now (`Player.canEat`: hungry, or food
/// that can always be eaten). A main hand that drinks or eats something else first is
/// used instead (`Consumable.canConsume`), and so is one whose other use succeeds (a
/// bow with arrows, a shield, a pearl: [`HudRecord::main_hand_uses`]).
pub(super) fn saturation_held_food(h: &HudRecord) -> Option<Food> {
    let selected = usize::try_from(h.selected).unwrap_or(0).min(OFF_HAND - 1);
    for slot in [selected, OFF_HAND] {
        let stack = &h.slots[slot];
        if stack.is_empty() {
            continue;
        }
        if stack.c.consumable.is_none() {
            if slot == selected && h.main_hand_uses {
                return None;
            }
            continue;
        }
        match stack.c.food {
            Some(food) if food.can_always_eat || h.food < 20 => return Some(food),
            // `canConsume` fails: the other hand is tried.
            Some(_) => continue,
            None => return None,
        }
    }
    None
}

/// `FoodData.add` (`FoodData.java:19-22`): the food and the saturation after eating.
pub(super) fn saturation_after_eating(food: i32, saturation: f32, eaten: Food) -> (i32, f32) {
    let food = (eaten.nutrition + food).clamp(0, 20);
    let s = eaten.saturation + saturation;
    // Mth.clamp(float).
    let saturation = if s < 0.0 { 0.0 } else { s.min(food as f32) };
    (food, saturation)
}

/// How strongly what eating would fill shows: up and down again every [`FLASH_TICKS`].
fn saturation_flash(ticks: i32, partial: f32) -> f32 {
    let t = (ticks.rem_euclid(FLASH_TICKS) as f32 + partial) / FLASH_TICKS as f32;
    let up_and_down = 1.0 - (2.0 * t - 1.0).abs();
    FLASH_MIN + (FLASH_MAX - FLASH_MIN) * up_and_down.clamp(0.0, 1.0)
}

/// `colour` with its alpha times `by`.
fn saturation_faded(colour: u32, by: f32) -> u32 {
    let a = ((colour >> 24) as f32 * by.clamp(0.0, 1.0)) as u32;
    a << 24 | colour & 0x00FF_FFFF
}

/// Which of the game's food sprites icon `i` shows for `food`: empty, half, full.
fn saturation_icon_state(i: i32, food: i32) -> usize {
    match (i * 2 + 1).cmp(&food) {
        Ordering::Less => 2,
        Ordering::Equal => 1,
        Ordering::Greater => 0,
    }
}

/// How much of icon `i` a saturation fills, 0 to 1 (two points an icon, as the food).
fn saturation_of_icon(i: i32, saturation: f32) -> f32 {
    (saturation - 2.0 * i as f32).clamp(0.0, 2.0) / 2.0
}

impl HudLayout {
    /// The marks on food icon `i`, drawn at `(x, y)` as the game drew it.
    pub(super) fn saturation_icon(
        &mut self,
        s: &HudSprites,
        plan: &SaturationPlan,
        hungry: usize,
        i: i32,
        x: i32,
        y: i32,
    ) {
        let now = saturation_of_icon(i, plan.saturation);
        let after = plan.after.map(|(food, saturation)| {
            let (was, will) = (
                saturation_icon_state(i, plan.food),
                saturation_icon_state(i, food),
            );
            if will > was {
                self.over.blit(
                    &s.food[hungry][will],
                    s.texture,
                    x,
                    y,
                    9,
                    9,
                    white(plan.flash),
                );
            }
            saturation_of_icon(i, saturation)
        });
        if !plan.style.rim {
            return;
        }
        let rim = &s.saturation_rim;
        self.saturation_rim(rim, x, y, 0.0, now, plan.style.colour);
        if let Some(after) = after {
            let colour = saturation_faded(plan.style.colour, plan.flash);
            self.saturation_rim(rim, x, y, now, after, colour);
        }
    }

    /// The rim's texels over the part of an icon at `(x, y)` from `from` to `to` of it,
    /// counted from its right: the row fills from the right, as the half icon is the
    /// right half.
    fn saturation_rim(
        &mut self,
        rim: &SaturationRim,
        x: i32,
        y: i32,
        from: f32,
        to: f32,
        colour: u32,
    ) {
        let [w, h] = rim.size.map(f32::from);
        if w == 0.0 || h == 0.0 || to <= from {
            return;
        }
        let column = |part: f32| (w - (w * part).ceil()).max(0.0) as u16;
        let (start, end) = (column(to), column(from));
        let (sx, sy) = (9.0 / w, 9.0 / h);
        let (x, y) = (x as f32, y as f32);
        for &[row, x0, x1] in &rim.runs {
            let (a, b) = (x0.max(start), x1.min(end));
            if a < b {
                let top = y + f32::from(row) * sy;
                self.over.fill_f32(
                    x + f32::from(a) * sx,
                    top,
                    x + f32::from(b) * sx,
                    top + sy,
                    colour,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;
    use std::time::Instant;

    use ruthenium_assets::Font;
    use ruthenium_assets::meta::GuiScaling;
    use ruthenium_sim::item::{Components, Consumable, Stack};

    use super::*;
    use crate::draw::SpriteInfo;
    use crate::hud::{HudHealth, HudMemory, HudOptions, HudView};

    /// Vanilla 26.3's `hud/food_empty`: which texels are opaque (`#` its black outline,
    /// `o` its grey inside).
    const FOOD_EMPTY: [&str; 9] = [
        "..##.....",
        ".#oo#....",
        "#oooo#...",
        "#ooooo#..",
        ".#oooo#..",
        "..#ooo#..",
        "...###o##",
        "......#o#",
        "......##.",
    ];

    fn vanilla_rim() -> SaturationRim {
        SaturationRim::from_opaque(9, 9, |x, y| {
            FOOD_EMPTY[y as usize].as_bytes()[x as usize] != b'.'
        })
    }

    /// The texels of a rim, as `#`s on rows.
    fn texels(rim: &SaturationRim) -> Vec<String> {
        let [w, h] = rim.size.map(usize::from);
        let mut rows = vec![vec![b'.'; w]; h];
        for &[y, x0, x1] in &rim.runs {
            for x in x0..x1 {
                rows[usize::from(y)][usize::from(x)] = b'#';
            }
        }
        rows.into_iter()
            .map(|r| String::from_utf8(r).unwrap())
            .collect()
    }

    #[test]
    fn the_rim_is_the_food_icons_outline() {
        // The black outline of vanilla's icon, all of it and nothing of the inside
        // (the inside texel at 6, 6 has opaque texels on its four sides).
        let outline: Vec<String> = FOOD_EMPTY.iter().map(|r| r.replace('o', ".")).collect();
        assert_eq!(texels(&vanilla_rim()), outline);
        // A texel on the sprite's edge is on the rim, and a clear sprite has none.
        let square = SaturationRim::from_opaque(3, 2, |_, _| true);
        assert_eq!(texels(&square), ["###", "###"]);
        assert_eq!(square.runs, [[0, 0, 3], [1, 0, 3]]);
        assert!(
            SaturationRim::from_opaque(4, 4, |_, _| false)
                .runs
                .is_empty()
        );
    }

    /// The food sprites' names by their first u, the rest `""`.
    struct Laid {
        names: Vec<String>,
        layout: HudLayout,
    }

    impl Laid {
        /// Every quad of the food row's line (y 200 to 202 at a GUI 240 high, shaken
        /// or not): its sprite's name (`""` for a fill), its rectangle and colour.
        fn row(&self) -> Vec<(String, [f32; 4], u32)> {
            self.layout
                .over
                .quads()
                .iter()
                .filter(|q| (199.0..=211.0).contains(&q.rect[1]) && q.rect[0] >= 213.0)
                .map(|q| {
                    let name = if q.texture == crate::NO_TEXTURE {
                        String::new()
                    } else {
                        self.names[q.uv[0] as usize].clone()
                    };
                    (name, q.rect, q.color)
                })
                .collect()
        }
    }

    fn lay(hud: &HudRecord, style: Option<SaturationStyle>) -> Laid {
        let names = RefCell::new(Vec::<String>::new());
        let mut sprites = HudSprites::with(7, |id| {
            let mut names = names.borrow_mut();
            names.push(id.path().to_owned());
            let n = (names.len() - 1) as f32;
            SpriteInfo {
                uv: [n, 0.0, n + 1.0, 1.0],
                width: 16,
                height: 16,
                scaling: GuiScaling::Stretch,
            }
        });
        sprites.saturation_set_rim(vanilla_rim());
        let view = HudView {
            hud,
            partial: 0.0,
            width: 427,
            height: 240,
            millis: 5000,
            now: Instant::now(),
            options: HudOptions {
                saturation: style,
                ..HudOptions::default()
            },
            chat: None,
            extras: None,
        };
        let mut layout = HudLayout::new();
        let font = Font::of_glyphs(std::iter::empty());
        let (mut health, mut memory) = (HudHealth::default(), HudMemory::default());
        layout.build(&sprites, &font, &(), &view, &mut health, &mut memory);
        Laid {
            names: names.into_inner(),
            layout,
        }
    }

    const GOLD: u32 = 0xFFFF_AA00;
    const STYLE: SaturationStyle = SaturationStyle {
        rim: true,
        held_food: true,
        colour: GOLD,
    };

    fn survivor(food: i32, saturation: f32) -> HudRecord {
        HudRecord {
            survival: true,
            health: 20.0,
            food,
            saturation,
            ..HudRecord::default()
        }
    }

    fn food(nutrition: i32, saturation: f32, can_always_eat: bool) -> Stack {
        let c = Components {
            consumable: Some(Consumable {
                consume_seconds: 1.6,
                animation: 1,
                sound: ruthenium_sim::sound::ItemSound::eat(),
                has_consume_particles: true,
            }),
            food: Some(Food {
                nutrition,
                saturation,
                can_always_eat,
            }),
            ..Components::default()
        };
        Stack {
            identity: 1,
            item: 1,
            count: 1,
            c: Arc::new(c),
            ..Stack::empty()
        }
    }

    /// The fills on the row: each one's left, top, right and colour.
    fn fills(l: &Laid) -> Vec<([f32; 4], u32)> {
        l.row()
            .into_iter()
            .filter(|(n, ..)| n.is_empty())
            .map(|(_, r, c)| (r, c))
            .collect()
    }

    /// Which icons (0: the rightmost) have fills of `colour`, and how many columns of
    /// each, counted from the icon's right.
    fn rimmed(l: &Laid, colour: u32) -> Vec<(i32, i32)> {
        // Each icon's marks follow its empty sprite; icon i stands from 304 - 8i - 9.
        let mut out: Vec<(i32, i32)> = Vec::new();
        let mut i = -1;
        for (name, [x0, ..], c) in l.row() {
            if name.starts_with("hud/food_empty") {
                i += 1;
            }
            if !name.is_empty() || c != colour {
                continue;
            }
            let left = 304.0 - 8.0 * i as f32 - 9.0;
            let columns = 9 - (x0 - left) as i32;
            match out.iter_mut().find(|(j, _)| *j == i) {
                Some((_, most)) => *most = (*most).max(columns),
                None => out.push((i, columns)),
            }
        }
        out
    }

    #[test]
    fn the_rim_fills_the_row_from_the_right_as_the_saturation() {
        // 3 points: the rightmost icon all round, the next one half (five of its nine
        // columns, from the right, as the game's half icon is its right half).
        let l = lay(&survivor(20, 3.0), Some(STYLE));
        assert_eq!(rimmed(&l, GOLD), [(0, 9), (1, 5)]);
        // The rightmost icon's rim, texel for texel: 21 texels in 16 runs.
        let row = l.row();
        let starts: Vec<usize> = (0..row.len())
            .filter(|&k| row[k].0 == "hud/food_empty")
            .collect();
        let first: Vec<[f32; 4]> = row[starts[0]..starts[1]]
            .iter()
            .filter(|(n, ..)| n.is_empty())
            .map(|(_, r, _)| *r)
            .collect();
        assert_eq!(first.len(), 16);
        let area: f32 = first.iter().map(|r| (r[2] - r[0]) * (r[3] - r[1])).sum();
        assert_eq!(area, 21.0);
        assert!(first.contains(&[297.0, 201.0, 299.0, 202.0]), "{first:?}");
        // A little is one column; 20 points all ten icons.
        let l = lay(&survivor(20, 0.1), Some(STYLE));
        assert_eq!(rimmed(&l, GOLD), [(0, 1)]);
        let l = lay(&survivor(20, 20.0), Some(STYLE));
        assert_eq!(
            rimmed(&l, GOLD),
            (0..10).map(|i| (i, 9)).collect::<Vec<_>>()
        );
        // Another colour, and no rim when it is off.
        let green = SaturationStyle {
            colour: 0xFF55_FF55,
            ..STYLE
        };
        assert_eq!(
            rimmed(&lay(&survivor(20, 3.0), Some(green)), 0xFF55_FF55).len(),
            2
        );
        let no_rim = SaturationStyle {
            rim: false,
            ..STYLE
        };
        assert!(fills(&lay(&survivor(20, 3.0), Some(no_rim))).is_empty());
    }

    #[test]
    fn off_or_unmarked_the_row_is_the_games() {
        // No saturation and food left: the row shakes as the game's random says; the
        // marks take nothing of it, so with them the game's quads are all there, in
        // their order and places, the marks after each icon.
        let mut hud = HudRecord {
            ticks: 14,
            ..survivor(2, 0.0)
        };
        hud.slots[0] = food(4, 9.6, false);
        let game = lay(&hud, None).row();
        let marked = lay(&hud, Some(STYLE)).row();
        assert!(marked.len() > game.len());
        let games: Vec<_> = marked
            .iter()
            .filter(|(n, _, c)| !n.is_empty() && *c == 0xFFFF_FFFF)
            .cloned()
            .collect();
        assert_eq!(games, game);
        assert!(game.iter().any(|(_, r, _)| r[1] != 201.0), "it shakes");
        // Riding something alive: nothing marked (the game draws its hearts there).
        let riding = HudRecord {
            vehicle_hearts: true,
            ..hud.clone()
        };
        assert_eq!(lay(&riding, Some(STYLE)).row(), lay(&riding, None).row());
        // Out of survival there is no row to mark.
        let creative = HudRecord {
            survival: false,
            ..hud
        };
        assert!(lay(&creative, Some(STYLE)).row().is_empty());
    }

    #[test]
    fn what_eating_the_food_in_hand_would_fill_flashes() {
        // 14 food and 2 saturation, a steak in hand (8 and 12.8): 20 and 14.8 after.
        let mut hud = survivor(14, 2.0);
        hud.slots[0] = food(8, 12.8, false);
        let l = lay(&hud, Some(STYLE));
        // The three icons it fills, full, faintly (ticks 0: the flash at its faintest).
        let faint = white(FLASH_MIN);
        let flashing: Vec<(String, f32)> = l
            .row()
            .into_iter()
            .filter(|(_, _, c)| *c == faint)
            .map(|(n, r, _)| (n, r[0]))
            .collect();
        let at = |i: i32| (304 - 8 * i - 9) as f32;
        assert_eq!(
            flashing,
            [7, 8, 9].map(|i| ("hud/food_full".to_owned(), at(i)))
        );
        // The rim: the first icon solid, the next six (and four columns of the
        // seventh: 0.8 of 9, up) faded.
        assert_eq!(rimmed(&l, GOLD), [(0, 9)]);
        let faded = saturation_faded(GOLD, FLASH_MIN);
        assert_eq!(faded, 0x33FF_AA00);
        assert_eq!(
            rimmed(&l, faded),
            [(1, 9), (2, 9), (3, 9), (4, 9), (5, 9), (6, 9), (7, 4)]
        );
        // Half way through its flash it is at its strongest.
        let strongest = lay(
            &HudRecord {
                ticks: 10,
                ..hud.clone()
            },
            Some(STYLE),
        );
        assert!(
            strongest
                .row()
                .iter()
                .any(|(n, _, c)| n == "hud/food_full" && *c == white(FLASH_MAX))
        );
        // Not when off.
        let without = SaturationStyle {
            held_food: false,
            ..STYLE
        };
        assert_eq!(rimmed(&lay(&hud, Some(without)), faded), []);
    }

    #[test]
    fn the_food_eaten_is_the_main_hands_else_the_off_hands_while_the_player_can_eat() {
        let steak = food(8, 12.8, false);
        let apple = food(4, 9.6, true);
        let mut hud = survivor(14, 2.0);
        assert_eq!(saturation_held_food(&hud), None);
        hud.slots[OFF_HAND] = apple.clone();
        assert_eq!(saturation_held_food(&hud), apple.c.food);
        hud.slots[3] = steak.clone();
        assert_eq!(
            saturation_held_food(&hud),
            apple.c.food,
            "not the selected slot"
        );
        hud.selected = 3;
        assert_eq!(saturation_held_food(&hud), steak.c.food);
        // Full: the steak cannot be eaten, the golden apple can.
        hud.food = 20;
        assert_eq!(saturation_held_food(&hud), apple.c.food);
        // Something drunk in the main hand is drunk, whatever the other hand holds.
        let potion = Stack {
            c: Arc::new(Components {
                food: None,
                ..(*steak.c).clone()
            }),
            ..steak.clone()
        };
        hud.slots[3] = potion;
        assert_eq!(saturation_held_food(&hud), None);
        // Food that is not eaten (no consumable) is passed over.
        hud.slots[3] = Stack {
            c: Arc::new(Components {
                consumable: None,
                ..(*steak.c).clone()
            }),
            ..steak
        };
        assert_eq!(saturation_held_food(&hud), apple.c.food);
        // Unless it takes the use itself (a bow with arrows, a shield): then nothing
        // is eaten.
        hud.main_hand_uses = true;
        assert_eq!(saturation_held_food(&hud), None);
        // (Said of the main hand: nothing in it, the off hand's food.)
        hud.slots[3] = Stack::empty();
        assert_eq!(saturation_held_food(&hud), apple.c.food);
    }

    #[test]
    fn eating_adds_as_food_data_does() {
        let eat = |nutrition, saturation| Food {
            nutrition,
            saturation,
            can_always_eat: false,
        };
        assert_eq!(saturation_after_eating(14, 2.0, eat(8, 12.8)), (20, 14.8));
        // The saturation stays within the food.
        assert_eq!(saturation_after_eating(2, 0.0, eat(2, 9.6)), (4, 4.0));
        assert_eq!(saturation_after_eating(19, 19.0, eat(4, 2.4)), (20, 20.0));
        assert_eq!(saturation_after_eating(5, 1.0, eat(-1, -3.0)), (4, 0.0));
    }

    #[test]
    fn the_flash_comes_and_goes() {
        assert_eq!(saturation_flash(0, 0.0), FLASH_MIN);
        assert_eq!(saturation_flash(10, 0.0), FLASH_MAX);
        assert_eq!(saturation_flash(20, 0.0), FLASH_MIN);
        assert!((saturation_flash(4, 0.5) - saturation_flash(15, 0.5)).abs() < 1e-6);
        assert!(saturation_flash(-3, 0.0) >= FLASH_MIN);
    }
}
