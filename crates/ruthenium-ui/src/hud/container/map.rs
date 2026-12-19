//! The maps a container screen shows: `MapRenderer`'s state of a map (its picture and
//! its decorations) and `GuiGraphicsExtractor.map`, which draws it.
//!
//! The picture is the renderer's texture of the map's colours, drawn as one quad. A
//! decoration is a sprite of the `map_decorations` atlas turned by sixteenths of a turn;
//! a GUI quad's texture cannot turn, so each of its texels is drawn as a quad of four free
//! corners in the texel's colour, where the turned sprite puts it. Sampled to the nearest
//! texel, as the map's pictures are, that is the same picture.

use std::collections::HashMap;
use std::sync::Arc;

use ruthenium_assets::Font;
use ruthenium_assets::atlas::Atlas;
use ruthenium_protocol::text::Lang;
use ruthenium_sim::map::{Decoration, MAP_SIZE, MapData, MapsView};
use ruthenium_sim::menu::Kind;
use ruthenium_sim::menu::work::Station;
use ruthenium_sim::session::ContainerView;

use super::super::HudLayout;
use super::super::text::{HudMemory, Wrap};
use crate::draw::DrawList;

const WHITE: u32 = 0xFFFF_FFFF;
/// The ground under a decoration's name (`Font.drawInBatch`'s background, `-2147483648`).
const NAME_GROUND: u32 = 0x8000_0000;

/// A sprite's texels, `0xAARRGGBB`, rows first from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Texels {
    width: u32,
    height: u32,
    argb: Vec<u32>,
}

/// The decorations' sprites (`textures/map/decorations/`, through the `map_decorations`
/// atlas), their texels kept on the CPU: see the module docs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MapDecorationSprites {
    by_name: HashMap<String, Texels>,
}

impl MapDecorationSprites {
    pub fn from_atlas(atlas: &Atlas) -> MapDecorationSprites {
        let Some(level) = atlas.levels.first() else {
            return MapDecorationSprites::default();
        };
        let by_name = atlas
            .sprites
            .iter()
            .map(|(id, s)| {
                let (x0, y0) = (s.x + s.padding, s.y + s.padding);
                let argb = (0..s.height)
                    .flat_map(|y| (0..s.width).map(move |x| (x0 + x, y0 + y)))
                    .map(|(x, y)| level.get(x, y))
                    .collect();
                let texels = Texels {
                    width: s.width,
                    height: s.height,
                    argb,
                };
                (id.to_string(), texels)
            })
            .collect();
        MapDecorationSprites { by_name }
    }

    /// A sprite of the `minecraft` namespace, or the missing one, as
    /// `TextureAtlas.getSprite` gives it.
    fn get(&self, name: &str) -> Option<&Texels> {
        let mut id = String::with_capacity(10 + name.len());
        id.push_str("minecraft:");
        id.push_str(name);
        (self.by_name.get(&id)).or_else(|| self.by_name.get("minecraft:missingno"))
    }

    /// A sprite's size and its texels as bytes of red, green, blue and alpha, its last row
    /// first: the way up `MapRenderer` draws it in the world.
    pub fn upside_down(&self, name: &str) -> Option<(u32, u32, Vec<u8>)> {
        let t = self.get(name)?;
        let rows = t.argb.chunks_exact(t.width.max(1) as usize);
        let texels = rows
            .rev()
            .flatten()
            .flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8])
            .collect();
        Some((t.width, t.height, texels))
    }

    /// Sprites of these names and texels (tests).
    #[cfg(test)]
    pub(in crate::hud) fn of(sprites: &[(&str, u32, u32, Vec<u32>)]) -> MapDecorationSprites {
        let by_name = sprites
            .iter()
            .map(|(n, width, height, argb)| {
                let texels = Texels {
                    width: *width,
                    height: *height,
                    argb: argb.clone(),
                };
                (format!("minecraft:{n}"), texels)
            })
            .collect();
        MapDecorationSprites { by_name }
    }
}

/// What a frame's container screen draws its maps from: the level's maps, the pictures
/// of those the renderer has on the GPU, and the decorations' sprites (none while
/// `--map-pictures off` turns the pictures off).
#[derive(Debug, Clone, Copy)]
pub struct MapPictures<'a> {
    pub maps: &'a MapsView,
    /// The maps' pictures ready to draw: the map's id and the renderer's texture index.
    pub textures: &'a [(i32, u32)],
    pub decorations: Option<&'a MapDecorationSprites>,
}

impl MapPictures<'_> {
    fn texture(&self, id: i32) -> Option<u32> {
        (self.textures.iter())
            .find(|(m, _)| *m == id)
            .map(|(_, t)| *t)
    }
}

/// The map a container screen shows, if it shows one: the cartography table's first
/// slot's (`CartographyTableScreen.extractBackground`).
pub fn shown_map(view: &ContainerView) -> Option<i32> {
    match view.kind {
        Kind::Station(Station::Cartography) => {
            view.stacks.first().and_then(ruthenium_sim::map::map_id)
        }
        _ => None,
    }
}

/// An affine pose as JOML's `Matrix3x2f` keeps one (`m00 m01 m10 m11 m20 m21`: a point
/// `(x, y)` goes to `(m00 x + m10 y + m20, m01 x + m11 y + m21)`), changed as its
/// methods change it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::hud) struct Pose([f32; 6]);

impl Pose {
    fn translation(x: f32, y: f32) -> Pose {
        Pose([1.0, 0.0, 0.0, 1.0, x, y])
    }

    fn translate(self, x: f32, y: f32) -> Pose {
        let [m00, m01, m10, m11, m20, m21] = self.0;
        Pose([
            m00,
            m01,
            m10,
            m11,
            m00 * x + m10 * y + m20,
            m01 * x + m11 * y + m21,
        ])
    }

    fn scale(self, s: f32) -> Pose {
        let [m00, m01, m10, m11, m20, m21] = self.0;
        Pose([m00 * s, m01 * s, m10 * s, m11 * s, m20, m21])
    }

    /// By `angle` radians, clockwise on the screen.
    fn rotate(self, angle: f32) -> Pose {
        let (sin, cos) = (f64::from(angle).sin() as f32, f64::from(angle).cos() as f32);
        let [m00, m01, m10, m11, m20, m21] = self.0;
        Pose([
            m00 * cos + m10 * sin,
            m01 * cos + m11 * sin,
            m00 * -sin + m10 * cos,
            m01 * -sin + m11 * cos,
            m20,
            m21,
        ])
    }

    pub(in crate::hud) fn apply(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [m00, m01, m10, m11, m20, m21] = self.0;
        [m00 * x + m10 * y + m20, m01 * x + m11 * y + m21]
    }
}

/// The pose a decoration's sprite is drawn under, from `-1` to `1` each way, on a map
/// drawn at `(x, y)` scaled by `k` (`GuiGraphicsExtractor.map`).
pub(in crate::hud) fn decoration_pose(x: f32, y: f32, k: f32, dx: i8, dy: i8, rot: u8) -> Pose {
    Pose::translation(x, y)
        .scale(k)
        .translate(f32::from(dx) / 2.0 + 64.0, f32::from(dy) / 2.0 + 64.0)
        .rotate(0.017_453_292 * f32::from(rot) * 360.0 / 16.0)
        .scale(4.0)
        .translate(-0.125, 0.125)
}

impl HudLayout {
    /// `CartographyTableScreen.extractMap`: map `id`'s picture under `translate(x, y)`
    /// and `scale(k)`, if its data and its picture are there. Into `under`, or into
    /// `over` for a later stratum (`nextStratum`, over the names before it); the
    /// decorations' names go over either.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::hud) fn map_picture(
        &mut self,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        pictures: &MapPictures<'_>,
        id: i32,
        data: &MapData,
        (x, y, k): (i32, i32, f32),
        later: bool,
    ) {
        let Some(texture) = pictures.texture(id) else {
            return;
        };
        let (x, y) = (x as f32, y as f32);
        let list = if later {
            &mut self.over
        } else {
            &mut self.under
        };
        let side = MAP_SIZE as f32 * k;
        list.fill_f32(x, y, x + side, y + side, WHITE);
        if let Some(q) = list.quads_mut().last_mut() {
            q.texture = texture;
            q.uv = [0.0, 0.0, 1.0, 1.0];
        }
        let shown = || data.decorations.iter().filter(|d| d.render_on_frame());
        if let Some(sprites) = pictures.decorations {
            for d in shown() {
                if let Some(t) = sprites.get(d.sprite()) {
                    decoration(list, t, &decoration_pose(x, y, k, d.x, d.y, d.rot));
                }
            }
        }
        for d in shown() {
            if let Some(name) = &d.name {
                self.map_name(font, lang, memory, name, d, (x, y, k));
            }
        }
    }

    /// A decoration's name under it, as wide as 25 map pixels at most and two thirds of
    /// the font's size at most, white on a dark ground.
    fn map_name(
        &mut self,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        name: &Arc<ruthenium_protocol::nbt::Tag>,
        d: &Decoration,
        (x, y, k): (f32, f32, f32),
    ) {
        let Some(line) = memory
            .lines(name, Wrap::Single, font, lang)
            .first()
            .cloned()
        else {
            return;
        };
        let width = line.width as f32;
        let scale = (25.0 / width).clamp(0.0, 6.0 / 9.0);
        let tx = f32::from(d.x) / 2.0 + 64.0 - width * scale / 2.0;
        let ty = f32::from(d.y) / 2.0 + 64.0 + 4.0;
        let (gx, gy, gs) = (x + k * tx, y + k * ty, k * scale);
        // (`Font.drawInBatch`'s background: a texel round the text and below it.)
        self.over.fill_f32(
            gx - gs,
            gy - gs,
            gx + gs * width,
            gy + gs * 9.0,
            NAME_GROUND,
        );
        self.map_text(&line, gx, gy, gs, WHITE, false);
    }
}

/// A turned sprite, a quad for each texel seen.
fn decoration(list: &mut DrawList, t: &Texels, pose: &Pose) {
    let (w, h) = (t.width as f32, t.height as f32);
    for (i, &argb) in t.argb.iter().enumerate() {
        if argb >> 24 == 0 {
            continue;
        }
        let (col, row) = ((i as u32 % t.width) as f32, (i as u32 / t.width) as f32);
        // The sprite fills -1 to 1, its top at the bottom (`v0` is `V1`).
        let (x0, x1) = (-1.0 + 2.0 * col / w, -1.0 + 2.0 * (col + 1.0) / w);
        let (y0, y1) = (1.0 - 2.0 * row / h, 1.0 - 2.0 * (row + 1.0) / h);
        let corners = [[x0, y0], [x1, y0], [x0, y1], [x1, y1]].map(|p| pose.apply(p));
        list.shape(corners, argb, [255; 4]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Corners of a decoration's square as 26.3's `Matrix3x2f` puts them (`MapGolden`):
    /// the cartography table's three places, three positions, every rotation.
    const CORNERS: &str = include_str!("map_corners_golden.txt");

    #[test]
    fn decorations_turn_as_vanillas_pose_turns_them() {
        let mut checked = 0;
        for line in CORNERS.lines().filter(|l| !l.is_empty()) {
            let v: Vec<&str> = line.split(' ').collect();
            let f = |i: usize| v[i].parse::<f32>().unwrap();
            let i = |i: usize| v[i].parse::<i32>().unwrap();
            let pose = decoration_pose(f(0), f(1), f(2), i(3) as i8, i(4) as i8, i(5) as u8);
            for (n, p) in [[-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0], [1.0, -1.0]]
                .into_iter()
                .enumerate()
            {
                let want = [6 + 2 * n, 7 + 2 * n].map(|i| f32::from_bits(v[i].parse().unwrap()));
                let got = pose.apply(p);
                for axis in 0..2 {
                    assert!(
                        (got[axis] - want[axis]).abs() < 1e-4,
                        "{line}: corner {n} is {got:?}, vanilla's {want:?}"
                    );
                }
            }
            checked += 1;
        }
        assert_eq!(checked, 3 * 3 * 16);
    }

    /// A sprite's texels land where the turned sprite has them: a 2 by 2 sprite turned a
    /// quarter, its top left texel (drawn at the bottom left, `v` flipped) going to the
    /// top left; a clear texel is left out.
    #[test]
    fn texels_are_quads_where_the_turned_sprite_puts_them() {
        let t = Texels {
            width: 2,
            height: 2,
            argb: vec![0xFF00_0001, 0x0000_0000, 0xFF00_0003, 0x8000_0004],
        };
        let mut list = DrawList::new();
        // The map at the origin, unscaled; the decoration at its centre, turned 90°.
        decoration(&mut list, &t, &decoration_pose(0.0, 0.0, 1.0, 0, 0, 4));
        let q = list.quads();
        assert_eq!(q.len(), 3);
        assert_eq!(
            q.iter().map(|q| q.color).collect::<Vec<_>>(),
            [0xFF00_0001, 0xFF00_0003, 0x8000_0004]
        );
        let centre = |q: &crate::draw::Quad| {
            let c = q.corners();
            [0, 1].map(|a| c.iter().map(|p| p[a]).sum::<f32>() / 4.0)
        };
        let near =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;
        // A texel's middle in the sprite's square, shifted and scaled, then turned a
        // quarter clockwise ((x, y) to (-y, x)) about the map's middle.
        let at = |lx: f32, ly: f32| {
            let (sx, sy) = (4.0 * (lx - 0.125), 4.0 * (ly + 0.125));
            [64.0 - sy, 64.0 + sx]
        };
        assert!(near(centre(&q[0]), at(-0.5, 0.5)), "{:?}", centre(&q[0]));
        assert!(near(centre(&q[1]), at(-0.5, -0.5)), "{:?}", centre(&q[1]));
        assert!(near(centre(&q[2]), at(0.5, -0.5)), "{:?}", centre(&q[2]));
    }
}
