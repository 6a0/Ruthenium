//! Server dialogs in vanilla's look (`client/gui/screens/dialog`): `DialogScreen` and its
//! kinds (`SimpleDialogScreen`, `MultiButtonDialogScreen`, `ServerLinksDialogScreen`,
//! `DialogListDialogScreen`), their bodies (`DialogBodyHandlers`) and inputs
//! (`InputControlHandlers`), and the screens around them: `WaitingForResponseScreen`
//! and the `ConfirmScreen`s (the custom screen warning, `ConfirmLinkScreen`, a command's
//! confirmation).
//!
//! A screen is laid out as vanilla lays it out (the `layout` module: header, a scrolled
//! body and footer for a dialog, a centred column for a confirmation), in GUI units for
//! the GUI scale, with the vanilla font; its widgets are vanilla's widgets
//! (`Button`, `EditBox`, `MultiLineEditBox`, `Checkbox`, `CycleButton`,
//! `AbstractSliderButton`, `FocusableTextWidget`, `ItemDisplayWidget`, `ImageButton`)
//! drawn with their sprites, with the focus, hover, tooltips and scrolling of
//! `Screen`, `ContainerEventHandler` and `AbstractScrollArea`. What the screen asks
//! for (an action to run, to close) is returned to the caller, which owns the screens'
//! order and the connection.
//!
//! Drawn as layers (`DialogLayers`): each a [`HudLayout`] drawn whole, clipped to a
//! rectangle where vanilla scissors (the scrolled body, a long label scrolling in its
//! button, a multi-line box's text).

pub mod layout;
#[cfg(test)]
mod layout_golden;
pub(in crate::hud) mod multiline;
mod widgets;

pub use widgets::{
    DialogItem, DialogScreen, DrawContext, Outcome, ScreenKind, UiEvent, UiKey, scancode,
};
pub(in crate::hud) use widgets::{DialogSprites, scroll_to};

use ruthenium_sim::item::Stack;

use super::HudLayout;

/// One layer of a screen: what it draws, and where (a scissor), if it is clipped.
#[derive(Debug, Default)]
pub struct DialogLayer {
    pub layout: HudLayout,
    pub clip: Option<[i32; 4]>,
}

/// A screen's layers for a frame, in the order they are drawn, and the stacks their
/// items show ([`super::HudItem::slot`] numbers them).
#[derive(Debug, Default)]
pub struct DialogLayers {
    layers: Vec<DialogLayer>,
    used: usize,
    pub stacks: Vec<Stack>,
    /// The screen's size in GUI units, as laid out.
    pub size: [i32; 2],
    /// Something is drawn this frame.
    pub shown: bool,
    /// How far what is under the screen is blurred (Menu Background Blur's radius,
    /// `GuiRenderState.blurBeforeThisStratum`): the world and the HUD, from 1 up.
    pub blur: u32,
}

impl DialogLayers {
    pub fn begin(&mut self) {
        self.used = 0;
        self.stacks.clear();
        self.shown = false;
        self.blur = 0;
    }

    /// The layers drawn this frame.
    pub fn layers(&self) -> &[DialogLayer] {
        &self.layers[..self.used]
    }

    /// A new layer, clipped to `clip` (x0, y0, x1, y1) if given.
    pub(crate) fn layer(&mut self, clip: Option<[i32; 4]>) -> &mut HudLayout {
        if self.used == self.layers.len() {
            self.layers.push(DialogLayer::default());
        }
        let l = &mut self.layers[self.used];
        self.used += 1;
        l.layout.clear();
        l.clip = clip;
        &mut l.layout
    }

    /// The last layer, to go on drawing in.
    pub(crate) fn current(&mut self) -> &mut HudLayout {
        if self.used == 0 {
            return self.layer(None);
        }
        &mut self.layers[self.used - 1].layout
    }

    /// The last layer, and the stacks the layers' items show (an item's tooltip lays out
    /// its own).
    pub(crate) fn current_and_stacks(&mut self) -> (&mut HudLayout, &mut Vec<Stack>) {
        if self.used == 0 {
            self.layer(None);
        }
        (&mut self.layers[self.used - 1].layout, &mut self.stacks)
    }

    pub(crate) fn current_clip(&self) -> Option<[i32; 4]> {
        self.used.checked_sub(1).and_then(|i| self.layers[i].clip)
    }
}

/// How far to the left a label `excess` wider than its room is at `millis` on the clock
/// (`ActiveTextCollector.defaultScrollingHelper`): to its end and back, two pixels a
/// second and never in less than three seconds.
pub(in crate::hud) fn scrolled(excess: i32, millis: i64) -> i32 {
    use std::f64::consts::{FRAC_PI_2, TAU};
    let max = f64::from(excess);
    let period = (max * 0.5).max(3.0);
    let turn = (TAU * (millis as f64 / 1000.0) / period).cos();
    (((FRAC_PI_2 * turn).sin() / 2.0 + 0.5) * max) as i32
}

/// Whether something of an item at `x`, `y` is inside `clip` (x0, y0, x1, y1).
pub(in crate::hud) fn item_shows([x, y]: [i32; 2], clip: [i32; 4]) -> bool {
    x < clip[2] && y < clip[3] && x + 16 > clip[0] && y + 16 > clip[1]
}

/// Clips a quad to `clip` (x0, y0, x1, y1), its texture coordinates with it; `None` if
/// nothing of it is left. A slanted quad's slant is kept as it is, and a shape
/// ([`crate::Quad::shape`]) that is partly inside is kept whole.
pub fn clip_quad(q: &crate::Quad, clip: [i32; 4]) -> Option<crate::Quad> {
    let [cx0, cy0, cx1, cy1] = clip.map(|v| v as f32);
    if q.is_shape() {
        let c = q.corners();
        let (lo, hi) = (
            |axis: usize| c.iter().map(|p| p[axis]).fold(f32::MAX, f32::min),
            |axis: usize| c.iter().map(|p| p[axis]).fold(f32::MIN, f32::max),
        );
        return (lo(0) < cx1 && hi(0) > cx0 && lo(1) < cy1 && hi(1) > cy0).then_some(*q);
    }
    let [x0, y0, x1, y1] = q.rect;
    let (nx0, ny0, nx1, ny1) = (x0.max(cx0), y0.max(cy0), x1.min(cx1), y1.min(cy1));
    if nx0 >= nx1 || ny0 >= ny1 {
        return None;
    }
    let mut out = *q;
    if q.texture != crate::NO_TEXTURE && x1 > x0 && y1 > y0 {
        let [u0, v0, u1, v1] = q.uv;
        let fx = |x: f32| u0 + (u1 - u0) * (x - x0) / (x1 - x0);
        let fy = |y: f32| v0 + (v1 - v0) * (y - y0) / (y1 - y0);
        out.uv = [fx(nx0), fy(ny0), fx(nx1), fy(ny1)];
    }
    out.rect = [nx0, ny0, nx1, ny1];
    Some(out)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_hits_golden;
