//! F3 + F4's game mode switcher over the HUD (`GameModeSwitcherScreen`'s
//! `extractBackground` and `extractRenderState`): its picture, the picked game mode's
//! name over it, the four slots with their items, the picked one framed, and the line
//! that names the key for the next.

use std::sync::{Arc, LazyLock};

use ruthenium_assets::Font;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::Lang;
use ruthenium_sim::game_mode_switcher::{GameModeIcon, SLOT, SLOT_PADDED, slot_at};
use ruthenium_sim::item::Stack;

use super::text::{HudMemory, Wrap};
use super::{HudItem, HudItemOwner, HudLayout, HudSprites, WHITE};
use crate::draw::SpriteInfo;
use ruthenium_assets::meta::GuiScaling;

/// The whole picture, of 128 by 128 texels (`SPRITE_SHEET_WIDTH`, `SPRITE_SHEET_HEIGHT`).
const PICTURE: SpriteInfo = SpriteInfo {
    uv: [0.0, 0.0, 1.0, 1.0],
    width: 128,
    height: 128,
    scaling: GuiScaling::Stretch,
};

/// The switcher's picture (`textures/gui/container/gamemode_switcher.png`), among the
/// screens' pictures under this name.
pub const GAME_MODE_SWITCHER_BACKGROUND: &str = "gamemode_switcher";
/// Its slot sprites (`SLOT_SPRITE`, `SELECTION_SPRITE`).
pub(super) const SPRITES: [&str; 2] = ["gamemode_switcher/slot", "gamemode_switcher/selection"];

/// What the switcher shows: the picked game mode and the four slots' items, in
/// [`GameModeIcon::ALL`]'s order.
#[derive(Debug, Clone, PartialEq)]
pub struct GameModeSwitcherView {
    pub selected: GameModeIcon,
    pub icons: [Stack; 4],
}

/// What a frame's switcher is drawn from.
#[derive(Debug, Clone, Copy)]
pub struct GameModeSwitcherDraw<'a> {
    pub view: &'a GameModeSwitcherView,
    /// The GUI's size in its own units.
    pub width: i32,
    pub height: i32,
    /// The picture, once it has arrived: the renderer's texture index.
    pub background: Option<u32>,
}

fn translated(key: &str) -> Arc<Tag> {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    Arc::new(Tag::Compound(c))
}

static NAMES: LazyLock<[Arc<Tag>; 4]> =
    LazyLock::new(|| GameModeIcon::ALL.map(|i| translated(i.name_key())));

/// `debug.gamemodes.select_next` with the key bound to the switcher's F4 in aqua
/// (`keyDebugSwitchGameMode.getTranslatedKeyMessage()`).
static SELECT_NEXT: LazyLock<Arc<Tag>> = LazyLock::new(|| {
    let mut key = Compound::new();
    key.put("keybind", Tag::String("key.debug.switchGameMode".into()));
    key.put("color", Tag::String("aqua".into()));
    let mut c = Compound::new();
    c.put(
        "translate",
        Tag::String("debug.gamemodes.select_next".into()),
    );
    c.put("with", Tag::List(vec![Tag::Compound(key)]));
    Arc::new(Tag::Compound(c))
});

impl HudLayout {
    /// Lays out the game mode switcher; `stacks` gets what its items show.
    pub fn game_mode_switcher(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        d: &GameModeSwitcherDraw<'_>,
        stacks: &mut Vec<Stack>,
    ) {
        self.clear();
        stacks.clear();
        memory.begin();
        let (cx, cy) = (d.width / 2, d.height / 2);
        // `extractBackground`: the picture alone, no darkening.
        if let Some(t) = d.background {
            let (x, y) = (cx - 62, cy - SLOT_PADDED - 27);
            self.under
                .blit_part(&PICTURE, t, [128, 128], [0, 0], x, y, 125, 75, WHITE);
        }
        // `centeredText`: the name over the slots, the key's line under them.
        let name = &NAMES[d.view.selected.index()];
        let name = memory.lines(name, Wrap::Single, font, lang)[0].clone();
        let x = cx - name.width / 2;
        self.styled(&name, [0, 0], 1, x, cy - SLOT_PADDED - 20, WHITE, true);
        let next = memory.lines(&SELECT_NEXT, Wrap::Single, font, lang)[0].clone();
        let x = cx - next.width / 2;
        self.styled(&next, [0, 0], 1, x, cy + 5, WHITE, true);
        let [slot, selection] = &sprites.game_mode_switcher;
        for icon in GameModeIcon::ALL {
            let (x, y) = slot_at(icon.index(), d.width, d.height);
            self.under
                .blit(slot, sprites.texture, x, y, SLOT, SLOT, WHITE);
            if icon == d.view.selected {
                self.under
                    .blit(selection, sprites.texture, x, y, SLOT, SLOT, WHITE);
            }
            // (`graphics.item`.)
            self.items.push(HudItem {
                slot: stacks.len(),
                x: x + 5,
                y: y + 5,
                squeeze: None,
                z: 0.0,
                owner: HudItemOwner::Player,
            });
            stacks.push(d.view.icons[icon.index()].clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use ruthenium_assets::font::Glyph;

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

    /// A stack told apart by its count.
    fn stack(n: i32) -> Stack {
        Stack {
            count: n,
            ..Stack::empty()
        }
    }

    #[test]
    fn it_lays_out_the_picture_the_slots_the_items_and_the_lines_as_vanilla() {
        let names = Names(RefCell::new(Vec::new()));
        let sprites = names.sprites();
        let font = font();
        let view = GameModeSwitcherView {
            selected: GameModeIcon::Adventure,
            icons: [stack(1), stack(2), stack(3), stack(4)],
        };
        let d = GameModeSwitcherDraw {
            view: &view,
            width: 427,
            height: 240,
            background: Some(3),
        };
        let mut l = HudLayout::default();
        let mut stacks = Vec::new();
        l.game_mode_switcher(
            &sprites,
            &font,
            &(),
            &mut HudMemory::default(),
            &d,
            &mut stacks,
        );
        // The picture: 125 by 75 of a 128 square, about the middle.
        let picture: Vec<_> = l.under.quads().iter().filter(|q| q.texture == 3).collect();
        assert_eq!(picture.len(), 1);
        assert_eq!(picture[0].rect, [151.0, 62.0, 276.0, 137.0]);
        assert_eq!(picture[0].uv, [0.0, 0.0, 125.0 / 128.0, 75.0 / 128.0]);
        // Four slots 31 apart from x = 154, one framed.
        let slots = names.of(&l.under, "gamemode_switcher/slot");
        assert_eq!(
            slots,
            [154, 185, 216, 247].map(|x| [x, 89, 26, 26]).to_vec()
        );
        let framed = names.of(&l.under, "gamemode_switcher/selection");
        assert_eq!(framed, [[216, 89, 26, 26]]);
        // Their items, 5 in.
        let items: Vec<_> = l
            .items
            .iter()
            .map(|i| (stacks[i.slot].count, i.x, i.y))
            .collect();
        assert_eq!(
            items,
            [(1, 159, 94), (2, 190, 94), (3, 221, 94), (4, 252, 94)]
        );
        // The name above, the key's line below, both centred, white with a shadow.
        let texts: Vec<_> = l.texts[..l.texts_used]
            .iter()
            .map(|t| {
                let s: String = t
                    .line
                    .as_ref()
                    .unwrap()
                    .chars
                    .iter()
                    .map(|(c, _)| *c)
                    .collect();
                (s, t.x as i32, t.y as i32, t.color, t.shadow)
            })
            .collect();
        let name = "gameMode.adventure";
        let next = "debug.gamemodes.select_next";
        assert_eq!(
            texts,
            [
                (name.into(), 213 - 6 * 18 / 2, 69, WHITE, true),
                (next.into(), 213 - 6 * 27 / 2, 125, WHITE, true),
            ]
        );
    }

    #[test]
    fn the_key_line_names_the_bound_key_in_aqua() {
        let lang = |k: &str| match k {
            "debug.gamemodes.select_next" => Some("%s Next"),
            _ => None,
        };
        struct L<F>(F);
        impl<F: Fn(&str) -> Option<&'static str>> Lang for L<F> {
            fn get(&self, key: &str) -> Option<&str> {
                (self.0)(key)
            }
        }
        let font = font();
        let mut memory = HudMemory::default();
        memory.begin();
        let line = memory.lines(&SELECT_NEXT, Wrap::Single, &font, &L(lang))[0].clone();
        let text: String = line.chars.iter().map(|(c, _)| *c).collect();
        // (Unbound to the player here: the binding's default key, F4.)
        assert!(text.ends_with(" Next"), "{text}");
        let key = &line.chars[..text.len() - " Next".len()];
        assert!(!key.is_empty());
        assert!(
            key.iter().all(|(_, s)| s.color == Some(0x55FFFF)),
            "{key:?}"
        );
        assert!(
            line.chars[text.len() - 4..]
                .iter()
                .all(|(_, s)| s.color.is_none())
        );
    }
}
