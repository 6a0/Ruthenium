//! What Ruthenium lays out over the game's HUD (its modules, the HUD editor's marks), in
//! the HUD's units: fills, the game's own sprites, items, and plain lines of text in the
//! game's font. They are drawn after the boss bars and before the sidebar, the chat and
//! the player list, so the game's own words stay over them.
//!
//! Items are drawn with the hotbar's, in one layer between the HUD's quads under them
//! and those over them: what is to be seen under an item (a module's ground) is marked
//! so ([`HudExtras::sink`]), and goes under all the items; the rest goes over them.

use ruthenium_sim::item::Stack;

use super::HudParts;
use crate::draw::{DrawList, Quad};

/// A line of text among the extras.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExtraText {
    pub text: String,
    /// Where it begins, in GUI units, and how much larger than those it is.
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    /// `0xAARRGGBB`.
    pub color: u32,
    pub shadow: bool,
    /// How many of the extras' quads are under it.
    pub at: usize,
}

/// A rounded slab among the extras: a module's ground in Ruthenium's space look. The
/// client draws the slabs with the menus' shapes, under the rest of the HUD.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExtraSlab {
    /// `x0, y0, x1, y1` in GUI units.
    pub rect: [f32; 4],
    /// Its corners' radius, in GUI units.
    pub radius: f32,
    /// `0xAARRGGBB`.
    pub color: u32,
}

/// One of the game's GUI sprites the extras can draw, over their rectangle as its
/// `gui` metadata says (stretched, tiled or in nine slices).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudSprite {
    /// An effect's icon (`Hud.getMobEffectSprite`: `mob_effect/<name>`), by its
    /// `minecraft:mob_effect` registry id; the missing sprite for one the game does not
    /// have.
    Effect(i32),
    /// An empty equipment slot's mark as the inventory shows it (`container/slot/...`):
    /// head, chest, legs, feet, then the main hand (a sword) and the off hand (a
    /// shield).
    EmptySlot(u8),
}

/// A picture of the client's own among the extras (a server's icon): a texture it
/// uploaded once, by its index in the renderer's texture table, read texel-exact with
/// its mip levels (so one made with them stays crisp when drawn smaller).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudImage {
    pub texture: u32,
}

/// An item among the extras: drawn as the hotbar draws its items, 16 units square at a
/// scale of 1, from its top left corner.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExtraItem {
    pub stack: Stack,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    /// How many of the extras' quads were laid out before it.
    pub at: usize,
    /// How opaque it is drawn (`None`: as it is): the HUD editor shows the items of a
    /// module that does not show faintly, as the rest of it.
    pub opacity: Option<f32>,
}

/// A sprite's quad until the HUD's sprites are known: its texture says so, and the
/// first of its texture coordinates is the sprite's place in [`HudExtras::sprites`].
pub const SPRITE_QUAD: u32 = u32::MAX - 1;

/// One frame's extras, in the order they are drawn.
#[derive(Debug, Default)]
pub struct HudExtras {
    quads: DrawList,
    texts: Vec<ExtraText>,
    /// How many of `texts` this frame uses: the rest keep their room for later.
    used: usize,
    /// Modules in Ruthenium's space look: their slabs, and their lines in Nunito (the
    /// client draws both, the game's font none of them; `at` says nothing there).
    slabs: Vec<ExtraSlab>,
    space_texts: Vec<ExtraText>,
    space_used: usize,
    /// From which slab and which line the space look's are on its top layer, over all
    /// the modules' words (the HUD editor's label), if any are.
    space_top: Option<[usize; 2]>,
    /// The game's own parts that modules move and change.
    pub parts: HudParts,
    /// The sprites of the quads marked [`SPRITE_QUAD`], and how large each was drawn
    /// (before the layout scaled it): a sprite that tiles or has nine slices is laid
    /// out at that size.
    sprites: Vec<(HudSprite, [f32; 2])>,
    /// The player's item cooldowns this frame: each group, and how much of it is left
    /// (0 to 1).
    cooldowns: Vec<(String, f32)>,
    items: Vec<ExtraItem>,
    /// Runs of `quads` (`from, to`, in order) that go under the items.
    under: Vec<[usize; 2]>,
    /// The game's own effect icons in the top right corner are not drawn this frame
    /// (a module shows the effects instead).
    pub effects_hide_vanilla: bool,
}

impl HudExtras {
    pub fn new() -> HudExtras {
        HudExtras::default()
    }

    pub fn clear(&mut self) {
        self.quads.clear();
        self.used = 0;
        self.slabs.clear();
        self.space_used = 0;
        self.space_top = None;
        self.parts = HudParts::default();
        self.sprites.clear();
        self.cooldowns.clear();
        self.items.clear();
        self.under.clear();
        self.effects_hide_vanilla = false;
    }

    /// Whether this frame's extras have anything the HUD's own layout draws: quads, texts
    /// in the game's font or items. Not the slabs and lines in the space look, which the
    /// client draws in a layer of their own, nor the changes to the game's own parts
    /// (`parts` and `effects_hide_vanilla`).
    pub fn has_draws(&self) -> bool {
        !self.quads.quads().is_empty() || self.used != 0 || !self.items.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        !self.has_draws()
            && self.slabs.is_empty()
            && self.space_used == 0
            && !self.effects_hide_vanilla
            && !self.parts.any()
    }

    /// A solid rectangle between two corners, in either order.
    pub fn fill(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: u32) {
        self.quads.fill_f32(x0, y0, x1, y1, color);
    }

    /// An untextured quad of any four corners: see [`crate::Quad::shape`].
    pub fn shape(&mut self, corners: [[f32; 2]; 4], color: u32, alpha: [u8; 4]) {
        self.quads.shape(corners, color, alpha);
    }

    /// One of the game's sprites over a rectangle between two corners, tinted with
    /// `color` (white: as it is).
    pub fn sprite(&mut self, sprite: HudSprite, x0: f32, y0: f32, x1: f32, y1: f32, color: u32) {
        self.quads.fill_f32(x0, y0, x1, y1, color);
        if let Some(q) = self.quads.quads_mut().last_mut() {
            q.texture = SPRITE_QUAD;
            q.uv = [self.sprites.len() as f32, 0.0, 0.0, 0.0];
        }
        self.sprites
            .push((sprite, [(x1 - x0).abs(), (y1 - y0).abs()]));
    }

    /// A picture of the client's own, stretched over a rectangle between two corners and
    /// tinted with `color` (white: as it is).
    pub fn image(&mut self, image: HudImage, x0: f32, y0: f32, x1: f32, y1: f32, color: u32) {
        self.quads.fill_f32(x0, y0, x1, y1, color);
        if let Some(q) = self.quads.quads_mut().last_mut() {
            q.texture = image.texture;
            q.uv = [0.0, 0.0, 1.0, 1.0];
        }
    }

    /// The sprite a quad marked [`SPRITE_QUAD`] stands for.
    pub fn sprite_of(&self, quad: &Quad) -> Option<HudSprite> {
        self.sprite_drawn(quad).map(|(sprite, _)| sprite)
    }

    /// The sprite a quad marked [`SPRITE_QUAD`] stands for, and how large it was drawn
    /// before the layout moved and scaled it.
    pub fn sprite_drawn(&self, quad: &Quad) -> Option<(HudSprite, [f32; 2])> {
        (quad.texture == SPRITE_QUAD)
            .then(|| self.sprites.get(quad.uv[0] as usize).copied())
            .flatten()
    }

    /// The player's item cooldowns for this frame: each group (`ItemCooldowns`) and how
    /// much of it is left (`getCooldownPercent`).
    pub fn set_cooldowns<'a>(&mut self, cooldowns: impl Iterator<Item = (&'a str, f32)>) {
        self.cooldowns.clear();
        self.cooldowns
            .extend(cooldowns.map(|(group, left)| (group.to_owned(), left)));
    }

    /// `GuiGraphicsExtractor.itemCooldown` (`GuiGraphicsExtractor.java:956`): over an
    /// item drawn 16 units square from `(x, y)`, as much of it as its cooldown has left,
    /// from the bottom up, in translucent white.
    pub fn item_cooldown(&mut self, stack: &Stack, x: f32, y: f32) {
        if self.cooldowns.is_empty() || stack.is_empty() {
            return;
        }
        let group = stack.cooldown_group();
        let Some(&(_, left)) = self.cooldowns.iter().find(|(g, _)| *g == group) else {
            return;
        };
        if left > 0.0 {
            let top = y + (16.0 * (1.0 - left)).floor();
            let bottom = top + (16.0 * left).ceil();
            self.fill(x, top, x + 16.0, bottom, super::COOLDOWN_COLOUR);
        }
    }

    /// An item, `scale` times 16 units square from `(x, y)`, over everything added
    /// before it but for what is sunk under the items.
    pub fn item(&mut self, stack: &Stack, x: f32, y: f32, scale: f32) {
        self.items.push(ExtraItem {
            stack: stack.clone(),
            x,
            y,
            scale,
            at: self.quads.quads().len(),
            opacity: None,
        });
    }

    pub fn items(&self) -> &[ExtraItem] {
        &self.items
    }

    pub fn items_mut(&mut self) -> &mut [ExtraItem] {
        &mut self.items
    }

    /// Quads `from..to` go under the items (all of them, and the hotbar's).
    pub fn sink(&mut self, from: usize, to: usize) {
        let to = to.min(self.quads.quads().len());
        if from < to {
            self.under.push([from, to]);
        }
    }

    /// Whether quad `i` goes under the items.
    pub fn is_under(&self, i: usize) -> bool {
        self.under.iter().any(|[a, b]| (*a..*b).contains(&i))
    }

    /// How many of the first `n` quads go over the items.
    pub fn over_before(&self, n: usize) -> usize {
        let sunk: usize = self
            .under
            .iter()
            .map(|[a, b]| (*b).min(n).saturating_sub(*a))
            .sum();
        n - sunk
    }

    /// A line of text from `(x, y)`, over everything added before it.
    pub fn text(
        &mut self,
        text: std::fmt::Arguments<'_>,
        x: f32,
        y: f32,
        color: u32,
        shadow: bool,
    ) {
        use std::fmt::Write;
        if self.used == self.texts.len() {
            self.texts.push(ExtraText::default());
        }
        let at = self.quads.quads().len();
        let t = &mut self.texts[self.used];
        self.used += 1;
        t.text.clear();
        let _ = t.text.write_fmt(text);
        (t.x, t.y, t.scale, t.color, t.shadow, t.at) = (x, y, 1.0, color, shadow, at);
    }

    /// A rounded slab between two corners (Ruthenium's space look).
    pub fn slab(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32, color: u32) {
        self.slabs.push(ExtraSlab {
            rect: [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)],
            radius,
            color,
        });
    }

    /// A line of text from `(x, y)` in Ruthenium's space look: in Nunito, its caps as
    /// high as the game's font's, over the slabs and all of the HUD.
    pub fn space_text(
        &mut self,
        text: std::fmt::Arguments<'_>,
        x: f32,
        y: f32,
        color: u32,
        shadow: bool,
    ) {
        use std::fmt::Write;
        if self.space_used == self.space_texts.len() {
            self.space_texts.push(ExtraText::default());
        }
        let t = &mut self.space_texts[self.space_used];
        self.space_used += 1;
        t.text.clear();
        let _ = t.text.write_fmt(text);
        (t.x, t.y, t.scale, t.color, t.shadow, t.at) = (x, y, 1.0, color, shadow, 0);
    }

    /// The slabs and lines in the space look from here on are on its top layer: over
    /// all the words before them, not under the HUD's own parts.
    pub fn begin_space_top(&mut self) {
        self.space_top
            .get_or_insert([self.slabs.len(), self.space_used]);
    }

    /// From which slab and which line the space look's are on its top layer.
    pub fn space_top(&self) -> [usize; 2] {
        self.space_top
            .unwrap_or([self.slabs.len(), self.space_used])
    }

    pub fn slabs(&self) -> &[ExtraSlab] {
        &self.slabs
    }

    pub fn slabs_mut(&mut self) -> &mut [ExtraSlab] {
        &mut self.slabs
    }

    pub fn space_texts(&self) -> &[ExtraText] {
        &self.space_texts[..self.space_used]
    }

    pub fn space_texts_mut(&mut self) -> &mut [ExtraText] {
        &mut self.space_texts[..self.space_used]
    }

    pub fn quads(&self) -> &[Quad] {
        self.quads.quads()
    }

    pub fn quads_mut(&mut self) -> &mut [Quad] {
        self.quads.quads_mut()
    }

    pub fn texts(&self) -> &[ExtraText] {
        &self.texts[..self.used]
    }

    pub fn texts_mut(&mut self) -> &mut [ExtraText] {
        &mut self.texts[..self.used]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprites_are_marked_and_sunk_quads_counted_out() {
        let mut e = HudExtras::new();
        e.fill(0.0, 0.0, 10.0, 10.0, 0x8000_0000);
        e.sprite(HudSprite::Effect(3), 1.0, 1.0, 19.0, 19.0, 0xFFFF_FFFF);
        e.sprite(HudSprite::EmptySlot(4), 1.0, 1.0, 17.0, 17.0, 0x80FF_FFFF);
        assert_eq!(e.sprite_of(&e.quads()[0]), None);
        assert_eq!(e.sprite_of(&e.quads()[1]), Some(HudSprite::Effect(3)));
        assert_eq!(e.sprite_of(&e.quads()[2]), Some(HudSprite::EmptySlot(4)));
        assert_eq!(e.quads()[2].rect, [1.0, 1.0, 17.0, 17.0]);
        // The ground under the items, the sprites over them.
        e.sink(0, 1);
        e.sink(3, 3);
        assert!(e.is_under(0) && !e.is_under(1) && !e.is_under(2));
        assert_eq!([0, 1, 2, 3].map(|n| e.over_before(n)), [0, 0, 1, 2]);
        assert!(!e.is_empty());
        e.clear();
        assert!(e.is_empty() && e.items().is_empty());
        // Hiding the game's effect icons is something to do, even with nothing drawn.
        e.effects_hide_vanilla = true;
        assert!(!e.is_empty());
    }

    #[test]
    fn images_keep_their_texture_and_are_no_sprites() {
        let mut e = HudExtras::new();
        e.image(HudImage { texture: 7 }, 3.0, 2.0, 11.0, 10.0, 0xFFFF_FFFF);
        let q = e.quads()[0];
        assert_eq!(
            (q.texture, q.uv, q.rect),
            (7, [0.0, 0.0, 1.0, 1.0], [3.0, 2.0, 11.0, 10.0])
        );
        assert_eq!(e.sprite_of(&q), None);
    }

    #[test]
    fn has_draws_is_false_when_only_vanilla_interface_parts_are_set() {
        let mut e = HudExtras::new();
        assert!(e.is_empty());
        assert!(!e.has_draws());
        // Populating vanilla interface parts (as `Menu::sync_hud_mods` does every frame)
        // makes `is_empty()` false, while `has_draws()` stays false so HUD layout caching hits.
        e.parts.bosses = Some(crate::hud::BossPart { place: None });
        e.parts.off.title = true;
        e.effects_hide_vanilla = true;
        assert!(!e.is_empty());
        assert!(!e.has_draws());
        // Nor do a module's slab and words in the space look, a layer of their own.
        e.slab(0.0, 0.0, 40.0, 10.0, 3.0, 0xA00C_0F1C);
        e.space_text(format_args!("240 FPS"), 2.0, 2.0, 0xFFFF_FFFF, false);
        assert!(!e.is_empty());
        assert!(!e.has_draws());
        // Anything the layout draws flips `has_draws()` to true.
        e.fill(0.0, 0.0, 4.0, 4.0, 0xFFFF_FFFF);
        assert!(e.has_draws());
        e.clear();
        assert!(!e.has_draws());
    }
}
