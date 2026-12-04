//! What Ruthenium lays out over the game's HUD (its modules, the HUD editor's marks), in
//! the HUD's units: fills, and plain lines of text in the game's font. They are drawn
//! after the boss bars and before the sidebar, the chat and the player list, so the
//! game's own words stay over them.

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

/// One frame's extras, in the order they are drawn.
#[derive(Debug, Default)]
pub struct HudExtras {
    quads: DrawList,
    texts: Vec<ExtraText>,
    /// How many of `texts` this frame uses: the rest keep their room for later.
    used: usize,
    /// The game's own parts that modules move and change.
    pub parts: HudParts,
}

impl HudExtras {
    pub fn new() -> HudExtras {
        HudExtras::default()
    }

    pub fn clear(&mut self) {
        self.quads.clear();
        self.used = 0;
        self.parts = HudParts::default();
    }

    pub fn is_empty(&self) -> bool {
        self.quads.quads().is_empty() && self.used == 0 && !self.parts.any()
    }

    /// A solid rectangle between two corners, in either order.
    pub fn fill(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: u32) {
        self.quads.fill_f32(x0, y0, x1, y1, color);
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
