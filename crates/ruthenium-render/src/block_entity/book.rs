//! Vanilla's `BookModel`, the enchanting table's book, posed (`BookModel.State`,
//! `setupAnim`), and where the enchanting table's screen draws it
//! (`GuiBookModelRenderer` inside `PictureInPictureRenderer.prepare`'s pose) and where
//! the table's own renderer does (`EnchantTableRenderer`: [`table_transform`], posed by
//! [`BookState::turned`] with the table's time). The model is the game's layer
//! [`LAYER`], its picture [`TEXTURE`].

use std::f32::consts::PI;

use ruthenium_javamath::mth;

use super::affine::Affine;
use super::model::Moved;

/// The model's layer (`ModelLayers.BOOK`).
pub const LAYER: &str = "minecraft:book#main";
/// Its picture below `textures/entity` (`EnchantmentScreen.ENCHANTING_BOOK_LOCATION`; the
/// block's `EnchantTableRenderer.BOOK_TEXTURE` is the same picture in the atlas of block
/// entities' pictures).
pub const TEXTURE: &str = "enchantment/enchanting_table_book";
/// The screen's box for the book, from the window's corner (`extractBook`: 38 by 31
/// GUI units at 14, 14), and how many GUI units a block is in it.
pub const GUI_BOX: [i32; 4] = [14, 14, 52, 45];
pub const GUI_SCALE: f32 = 40.0;
/// `GuiBookModelRenderer.getTranslateY`: the model's origin is this many GUI units
/// below the box's top.
const GUI_DOWN: f32 = 17.0;
/// `Axis.rotateDegrees`' factor.
const DEGREES: f32 = 0.017_453_292;

/// How the book is posed (`BookModel.State`): how far its covers are apart, in
/// radians each side, and how far each of the two loose leaves has turned, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BookState {
    pub openness: f32,
    pub page_flip1: f32,
    pub page_flip2: f32,
}

impl BookState {
    /// `BookModel.State.forAnimation`: `openness` (0 to 1) wide open is a quarter turn
    /// and a bit, breathing with `progress` (the block's ticks; 0 on the screen).
    pub fn for_animation(
        progress: f32,
        page_flip1: f32,
        page_flip2: f32,
        openness: f32,
    ) -> BookState {
        let breath = mth::sin(f64::from(progress * 0.02)) * 0.1 + 1.25;
        BookState {
            openness: breath * openness,
            page_flip1,
            page_flip2,
        }
    }

    /// The book open `open` (0 to 1) with its pages turned `flip` pages: each leaf turns
    /// over in the middle five eighths of a page, the second half a page behind the
    /// first (`GuiBookModelRenderer.renderToTexture`, `EnchantTableRenderer.submit`).
    pub fn turned(progress: f32, flip: f32, open: f32) -> BookState {
        let leaf = |behind: f32| (frac(flip + behind) * 1.6 - 0.3).clamp(0.0, 1.0);
        BookState::for_animation(progress, leaf(0.25), leaf(0.75), open)
    }

    /// `BookModel.setupAnim`: the covers and the pages open about the spine, the pages
    /// and the leaves stand off it as far as the book is open, and each leaf turns from
    /// the right-hand pages to the left-hand ones. Every part is shown.
    pub fn pose(&self, name: &str, m: &mut Moved) -> bool {
        let o = self.openness;
        let off_spine = mth::sin(f64::from(o));
        match name {
            "left_lid" => m.rotation[1] = PI + o,
            "right_lid" => m.rotation[1] = -o,
            "left_pages" => {
                m.rotation[1] = o;
                m.position[0] = off_spine;
            }
            "right_pages" => {
                m.rotation[1] = -o;
                m.position[0] = off_spine;
            }
            "flip_page1" | "flip_page2" => {
                let flip = if name == "flip_page1" {
                    self.page_flip1
                } else {
                    self.page_flip2
                };
                m.rotation[1] = o - o * 2.0 * flip;
                m.position[0] = off_spine;
            }
            _ => {}
        }
        true
    }
}

/// `Mth.frac` of a float: what is above the whole number below it.
fn frac(v: f32) -> f32 {
    v - mth::floor_f32(v) as f32
}

/// Where the screen draws the book open `open` in its box `rect` (`[x0, y0, x1, y1]`,
/// GUI units), in the GUI's pixels at `gui_scale` (x to the right, y down, z towards
/// the eye): the box's picture is drawn at the GUI's scale (`PictureInPictureRenderer`:
/// its middle, `GUI_DOWN` units below its top, `GUI_SCALE` units a block), the book
/// turned to face the eye and tilted back, and as it shuts it turns away and slides
/// back (`GuiBookModelRenderer.renderToTexture`).
pub fn gui_transform(rect: [i32; 4], gui_scale: f32, open: f32) -> Affine {
    let width = (rect[2] - rect[0]) as f32 * gui_scale;
    let s = gui_scale * GUI_SCALE;
    let shut = 1.0 - open;
    Affine::IDENTITY
        .translate([
            rect[0] as f32 * gui_scale + width / 2.0,
            rect[1] as f32 * gui_scale + GUI_DOWN * gui_scale,
            0.0,
        ])
        .scale([s, s, -s])
        .rotate_y(180.0 * DEGREES)
        .rotate_x(25.0 * DEGREES)
        .translate([shut * 0.2, shut * 0.1, shut * 0.25])
        .rotate_y((-shut * 90.0 - 90.0) * DEGREES)
        .rotate_x(180.0 * DEGREES)
}

/// Where the enchanting table's own renderer draws its book, in the block's space (its
/// corner at the origin), `time` ticks into the table's life and facing `y_rot`
/// radians (`EnchantTableRenderer.submit`): three quarters of a block over the middle of
/// the table and a tenth more, bobbing a hundredth of a block, turned the other way about
/// the vertical and tipped on its back edge 80 degrees.
pub fn table_transform(time: f32, y_rot: f32) -> Affine {
    let bob = 0.1 + mth::sin(f64::from(time * 0.1)) * 0.01;
    Affine::IDENTITY
        .translate([0.5, 0.75, 0.5])
        .translate([0.0, bob, 0.0])
        .rotate_y(-y_rot)
        .rotate_z(80.0 * DEGREES)
}

#[cfg(test)]
#[allow(clippy::approx_constant, clippy::type_complexity)]
mod golden;

#[cfg(test)]
#[allow(clippy::approx_constant, clippy::excessive_precision)]
mod table_golden;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ruthenium_prepare::exporters::{ModelFace, ModelPart as LayerPart};

    use super::*;
    use crate::block_entity::model::{Model, ModelSet};

    /// The models with the book's parts where the game rests them, each with a face
    /// (only parts with faces are drawn), and the others empty.
    fn models() -> ModelSet {
        let empty = LayerPart {
            position: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            faces: Vec::new(),
            children: Vec::new(),
        };
        let face = ModelFace {
            normal: [0.0, 0.0, 1.0],
            corners: [[0.0; 5]; 4],
        };
        let mut layers = BTreeMap::new();
        for m in Model::ALL {
            layers.insert(m.layer().to_owned(), empty.clone());
        }
        let children = golden::REST
            .iter()
            .map(|(path, n)| {
                let part = LayerPart {
                    position: [n[0], n[1], n[2]],
                    rotation: [n[3], n[4], n[5]],
                    scale: [n[6], n[7], n[8]],
                    faces: vec![face],
                    children: Vec::new(),
                };
                (path.trim_start_matches('/').to_owned(), part)
            })
            .collect();
        layers.insert(
            LAYER.to_owned(),
            LayerPart {
                children,
                ..empty.clone()
            },
        );
        ModelSet::new(&layers.into_iter().collect()).unwrap()
    }

    fn close(got: Affine, want: &[f32; 12], what: &str) {
        for (i, (g, w)) in got.0.as_flattened().iter().zip(want).enumerate() {
            assert!(
                (g - w).abs() < 1e-3,
                "{what}: {i}: {g} is not {w}\n{got:?}\n{want:?}"
            );
        }
    }

    /// The screen's book against vanilla's own renderer and model (`BookGolden`): the
    /// state it poses the model with, the pose it gives it, and each part's place.
    #[test]
    fn the_screens_book_is_where_vanillas_is() {
        let set = models();
        for (gs, open, flip, light, state, pose, parts) in golden::GUI {
            let what = format!("scale {gs}, open {open}, flip {flip}");
            assert_eq!(*light, 0x00F0_00F0, "{what}: full light");
            let got = BookState::turned(0.0, *flip, *open);
            assert_eq!(
                [got.openness, got.page_flip1, got.page_flip2],
                *state,
                "{what}"
            );
            let at = gui_transform([0, 0, 38, 31], *gs as f32, *open);
            close(at, pose, &what);
            let drawn = set.layer_drawn_parts(LAYER, |_, name, m| got.pose(name, m));
            assert_eq!(drawn.len(), parts.len(), "{what}");
            for (path, want) in *parts {
                let (_, t) = drawn
                    .iter()
                    .find(|(p, _)| p == path)
                    .unwrap_or_else(|| panic!("{what}: no {path}"));
                close(at.then_inner(*t), want, &format!("{what}, {path}"));
            }
        }
    }

    /// The table's book against vanilla's own renderer and model (`EnchantTableGolden`),
    /// for states the table's ticks reach: the state it poses the model with, the pose it
    /// gives it in the block, and each part's place.
    #[test]
    fn the_tables_book_is_where_vanillas_is() {
        let set = models();
        assert!(table_golden::WORLD.len() > 20);
        for ([flip, open, time, y_rot], state, pose, parts) in table_golden::WORLD {
            let what = format!("flip {flip}, open {open}, time {time}, y_rot {y_rot}");
            let got = BookState::turned(*time, *flip, *open);
            assert_eq!(
                [got.openness, got.page_flip1, got.page_flip2].map(f32::to_bits),
                state.map(f32::to_bits),
                "{what}"
            );
            let at = table_transform(*time, *y_rot);
            close(at, pose, &what);
            let drawn = set.layer_drawn_parts(LAYER, |_, name, m| got.pose(name, m));
            assert_eq!(drawn.len(), parts.len(), "{what}");
            for (path, want) in *parts {
                let (_, t) = drawn
                    .iter()
                    .find(|(p, _)| p == path)
                    .unwrap_or_else(|| panic!("{what}: no {path}"));
                close(at.then_inner(*t), want, &format!("{what}, {path}"));
            }
        }
    }

    #[test]
    fn the_books_state_breathes_as_vanillas() {
        for (input, want) in golden::STATES {
            let [progress, f1, f2, open] = *input;
            let got = BookState::for_animation(progress, f1, f2, open);
            assert_eq!(
                [got.openness, got.page_flip1, got.page_flip2],
                *want,
                "{input:?}"
            );
        }
    }

    /// The box is drawn where the screen puts it: only moved by its corner.
    #[test]
    fn the_box_moves_the_book_by_its_corner() {
        let here = gui_transform([0, 0, 38, 31], 3.0, 0.4);
        let there = gui_transform([100, 7, 138, 38], 3.0, 0.4);
        for r in 0..3 {
            for c in 0..3 {
                assert_eq!(here.0[r][c], there.0[r][c]);
            }
        }
        assert!((there.0[0][3] - here.0[0][3] - 300.0).abs() < 1e-3);
        assert!((there.0[1][3] - here.0[1][3] - 21.0).abs() < 1e-3);
        assert_eq!(there.0[2][3], here.0[2][3]);
    }
}
