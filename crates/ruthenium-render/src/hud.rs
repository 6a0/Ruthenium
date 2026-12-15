//! The HUD over the world: `ruthenium-ui` lays it out from what a frame of the game
//! thread says of the player, and it is drawn here in vanilla's order: the crosshair, the
//! quads under the hotbar's items, the items (models, seen straight on with the lights of
//! a GUI), and the quads over them with the texts between them.

use std::sync::Arc;

use ruthenium_assets::atlas::Atlas;
use ruthenium_gpu::{
    Arrival, DepthTarget, Encoder, FrameData, Gpu, Pass, Pipelines, TextureDesc, TextureId,
    TextureTable, UploadRing, vk,
};
use ruthenium_protocol::item::ComponentPatch;
use ruthenium_protocol::text::{BoundKeys, WithKeys};
use ruthenium_sim::hud::OFF_HAND;
use ruthenium_sim::item::Stack;
use ruthenium_sim::scene::{Frame, Terrain};
use ruthenium_sim::session::ContainerView;
use ruthenium_ui::hud::dialog::DialogLayers;
use ruthenium_ui::hud::{
    ChatInput, ChatShown, ContainerDraw, HudExtras, HudHealth, HudItem, HudLayout, HudMemory,
    HudOptions, HudSprites, HudView,
};
use ruthenium_ui::{GuiScale, NO_TEXTURE, Quad, Sprites};

use crate::block_entity::avatar::InventoryPreview;
use crate::block_entity::renderer::{
    AtlasItemResult, BlockEntityRenderer, GuiBanner, GuiItems, GuiPlayer,
};
use crate::gui;
use crate::pipelines::PipelineId;
use crate::sky::SkyImage;

/// How much of the way to the darkness around the eyes the vignette goes in a tick.
const VIGNETTE_STEP: f32 = 0.01;
/// Ticks at most that a frame takes the vignette on by: after a pause it does not catch
/// up for long.
const VIGNETTE_TICKS: u64 = 200;

/// `Lightmap.getBrightness`: how bright light of `level` (0 to 15) is in a dimension
/// with that ambient light.
fn brightness(ambient: f32, level: i32) -> f32 {
    let v = level as f32 / 15.0;
    let curved = v / (4.0 - 3.0 * v);
    curved + ambient * (1.0 - curved)
}

/// The light around the eyes, which the vignette follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EyeLight {
    /// `getMaxLocalRawBrightness` at the eyes: the block's light or the sky's less what
    /// the sky lacks now, whichever is more.
    pub level: i32,
    /// The dimension's ambient light.
    pub ambient: f32,
}

impl EyeLight {
    /// The light in the block of the player's eyes as its last tick left them
    /// (`Hud.updateVignetteBrightness`: the camera entity's position and its own eye
    /// height), not where the camera is drawn between two ticks: whether a frame
    /// comes early or late in the tick, the vignette takes the same light.
    pub(crate) fn at_eyes(terrain: &Terrain, frame: &Frame, sky_darken: i32) -> EyeLight {
        let p = &frame.player;
        let eyes = [
            p.position[0],
            p.position[1] + f64::from(p.eye_height),
            p.position[2],
        ]
        .map(|c| c.floor() as i32);
        let (block, sky) = terrain.probe(eyes).map_or((0, 15), |p| {
            (i32::from(p.block_light), i32::from(p.sky_light))
        });
        EyeLight {
            level: block.max(sky - sky_darken),
            ambient: frame.environment.ambient_light,
        }
    }
}

/// Grid resolution per axis for vignette tile culling. Each cell stores the conservative
/// maximum RGB channel reachable by bilinear (`LinearRepeat`) taps inside that cell, so
/// empty interior tiles are never rasterised or texture-fetched.
const VIGNETTE_GRID: usize = 64;
/// Under `Blend::Darken` (`dst * (1 - src)`), a tile whose peak channel satisfies
/// `tile_max * darkness <= 124` has `src <= 124 / 65025 < 0.49 / 255` everywhere — every
/// fragment would be discarded by `vignette.frag` and leaves UNORM8 `dst` bit-identical.
const VIGNETTE_DISCARD_PRODUCT: u32 = 124;

/// Builds the conservative per-cell maximum RGB table for a `LinearRepeat` vignette image.
fn vignette_tile_maxima(image: &SkyImage) -> [u8; VIGNETTE_GRID * VIGNETTE_GRID] {
    let mut tiles = [255u8; VIGNETTE_GRID * VIGNETTE_GRID];
    let (w, h) = (image.width as i32, image.height as i32);
    if w <= 0 || h <= 0 || image.rgba.len() != image.width as usize * image.height as usize * 4 {
        return tiles;
    }
    let n = VIGNETTE_GRID as f32;
    for gy in 0..VIGNETTE_GRID {
        // Exact bilinear tap range for v in [gy/N, (gy+1)/N].
        let ty0 = (gy as f32 * h as f32 / n - 0.5).floor() as i32;
        let ty1 = ((gy + 1) as f32 * h as f32 / n - 0.5).floor() as i32 + 1;
        for gx in 0..VIGNETTE_GRID {
            let tx0 = (gx as f32 * w as f32 / n - 0.5).floor() as i32;
            let tx1 = ((gx + 1) as f32 * w as f32 / n - 0.5).floor() as i32 + 1;
            let mut peak = 0u8;
            for ty in ty0..=ty1 {
                let y = ty.rem_euclid(h) as usize;
                let row = y * image.width as usize;
                for tx in tx0..=tx1 {
                    let x = tx.rem_euclid(w) as usize;
                    let at = (row + x) * 4;
                    let c = image.rgba[at]
                        .max(image.rgba[at + 1])
                        .max(image.rgba[at + 2]);
                    if c > peak {
                        peak = c;
                        if peak == 255 {
                            break;
                        }
                    }
                }
                if peak == 255 {
                    break;
                }
            }
            tiles[gy * VIGNETTE_GRID + gx] = peak;
        }
    }
    tiles
}

/// Emits coalesced axis-aligned quads covering exactly the active vignette tiles
/// (`tile_max * darkness > VIGNETTE_DISCARD_PRODUCT`), merging adjacent active runs
/// horizontally and identical row run patterns vertically. Skips all zero-effect interior
/// tiles without needing a per-fragment `discard`.
fn build_vignette_quads(
    tiles: &[u8; VIGNETTE_GRID * VIGNETTE_GRID],
    width: f32,
    height: f32,
    colour: u32,
    texture: u32,
    out: &mut Vec<Quad>,
) {
    out.clear();
    let darkness = colour & 0xFF;
    if darkness == 0 {
        return;
    }
    let inv = 1.0 / VIGNETTE_GRID as f32;
    let quad = |x0: usize, y0: usize, x1: usize, y1: usize| {
        let (u0, v0, u1, v1) = (
            x0 as f32 * inv,
            y0 as f32 * inv,
            x1 as f32 * inv,
            y1 as f32 * inv,
        );
        Quad {
            rect: [width * u0, height * v0, width * u1, height * v1],
            uv: [u0, v0, u1, v1],
            color: colour,
            texture,
            slant: [0.0; 2],
        }
    };
    let mut prev_runs: Vec<(usize, usize)> = Vec::new();
    let mut cur_runs: Vec<(usize, usize)> = Vec::new();
    let mut band_y0 = 0usize;
    for gy in 0..VIGNETTE_GRID {
        let row = gy * VIGNETTE_GRID;
        cur_runs.clear();
        let mut gx = 0;
        while gx < VIGNETTE_GRID {
            if u32::from(tiles[row + gx]) * darkness <= VIGNETTE_DISCARD_PRODUCT {
                gx += 1;
                continue;
            }
            let start = gx;
            gx += 1;
            while gx < VIGNETTE_GRID
                && u32::from(tiles[row + gx]) * darkness > VIGNETTE_DISCARD_PRODUCT
            {
                gx += 1;
            }
            cur_runs.push((start, gx));
        }
        if gy > 0 && cur_runs != prev_runs {
            for &(x0, x1) in &prev_runs {
                out.push(quad(x0, band_y0, x1, gy));
            }
            band_y0 = gy;
            std::mem::swap(&mut prev_runs, &mut cur_runs);
        } else if gy == 0 {
            std::mem::swap(&mut prev_runs, &mut cur_runs);
        }
    }
    for &(x0, x1) in &prev_runs {
        out.push(quad(x0, band_y0, x1, VIGNETTE_GRID));
    }
}

/// The vignette (`Hud.updateVignetteBrightness`, `extractVignette`): how dark it is, and
/// the ticks it has taken in.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Vignette {
    darkness: f32,
    /// The level and its tick the darkness is of.
    at: Option<(u64, u64)>,
}

impl Vignette {
    /// Takes the vignette on to tick `ticks` of level `epoch`, in light `light`: a
    /// hundredth of the way to the darkness there with every tick.
    fn update(&mut self, epoch: u64, ticks: u64, light: EyeLight) {
        let elapsed = match self.at {
            Some((level, last)) if level == epoch => ticks.saturating_sub(last),
            _ => 0,
        };
        let target = (1.0 - brightness(light.ambient, light.level)).clamp(0.0, 1.0);
        for _ in 0..elapsed.min(VIGNETTE_TICKS) {
            self.darkness += (target - self.darkness) * VIGNETTE_STEP;
        }
        self.at = Some((epoch, ticks));
    }

    /// The colour its picture is drawn in: what it takes from what is behind it
    /// (`ARGB.colorFromFloat(1, b, b, b)`).
    fn colour(&self) -> u32 {
        let b = (self.darkness.clamp(0.0, 1.0) * 255.0).floor() as u32;
        0xFF00_0000 | b << 16 | b << 8 | b
    }
}

/// How a frame's HUD is to be drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HudParams {
    /// The GUI Scale option: the largest scale taken, or 0 for the largest that fits.
    pub gui_scale: u32,
    /// Force Unicode Font: an odd GUI scale goes one up (`Window.calculateScale`).
    pub force_unicode: bool,
    pub options: HudOptions,
    /// The Vignette option: whether the frame's corners darken in the dark.
    pub vignette: bool,
    /// A clock in milliseconds that only goes on (`Util.getMillis`).
    pub millis: i64,
    /// The time itself.
    pub now: std::time::Instant,
}

/// What the last frame's HUD was made of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HudStats {
    pub quads: u32,
    pub items: u32,
    pub glyphs: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: EyeLight = EyeLight {
        level: 15,
        ambient: 0.0,
    };

    #[test]
    fn light_is_as_bright_as_the_games_curve_says() {
        assert_eq!(brightness(0.0, 15), 1.0);
        assert_eq!(brightness(0.0, 0), 0.0);
        // 4 of 15: v / (4 - 3v).
        assert!((brightness(0.0, 4) - 1.0 / 12.0).abs() < 1e-6);
        // The Nether's ambient light lifts the dark a tenth of the way.
        assert_eq!(brightness(0.1, 0), 0.1);
        assert_eq!(brightness(0.1, 15), 1.0);
    }

    #[test]
    fn the_vignette_follows_the_light_a_hundredth_a_tick() {
        let mut v = Vignette {
            darkness: 1.0,
            at: None,
        };
        // The first frame of a level only notes its tick.
        v.update(1, 100, DAY);
        assert_eq!(v.darkness, 1.0);
        assert_eq!(v.colour(), 0xFFFF_FFFF);
        // In daylight it fades: a hundredth of what is left with each tick.
        v.update(1, 101, DAY);
        assert_eq!(v.darkness, 0.99);
        assert_eq!(v.colour(), 0xFFFC_FCFC);
        v.update(1, 103, DAY);
        assert!((v.darkness - 0.99f32.powi(3)).abs() < 1e-6);
        // Frames within a tick change nothing.
        let before = v;
        v.update(1, 103, DAY);
        assert_eq!(v, before);
        // In the dark it comes back, towards what the light there leaves.
        let night = EyeLight {
            level: 4,
            ambient: 0.0,
        };
        for tick in 104..2000 {
            v.update(1, tick, night);
        }
        assert!((v.darkness - 11.0 / 12.0).abs() < 1e-4);
        assert_eq!(v.colour(), 0xFFE9_E9E9);
        // Another level's ticks are not counted from this one's, and a long pause is not
        // caught up with for ever.
        let before = v.darkness;
        v.update(2, 5000, DAY);
        assert_eq!(v.darkness, before);
        v.update(2, 5000 + 1_000_000, DAY);
        assert!((v.darkness - before * 0.99f32.powi(200)).abs() < 1e-4);
    }

    /// A tick that took the eyes from a lit block up into a dark one: the vignette
    /// takes the dark one's light whenever in the tick the frame is drawn, as the game
    /// reads it at the player's eyes and not at the camera drawn between the ticks.
    #[test]
    fn the_vignette_takes_the_light_where_the_tick_left_the_eyes() {
        use crate::terrain::testing::{self, World};
        let mut w = World::new(&[(0, 0)]);
        // Blocks 16 to 31 high: no sky, block light 4 (as the server sends it for a
        // section with a block in it).
        w.set(0, 30, 0, testing::stone());
        w.light(0, 1, 0, 0, 4);
        w.publish();
        let mut frame = Frame::new(
            std::time::Instant::now(),
            Arc::default(),
            Arc::from("minecraft:overworld"),
        );
        frame.player.old_position = [8.5, 14.0, 8.5];
        frame.player.position = [8.5, 14.5, 8.5];
        frame.player.eye_height = 1.62;
        let light = w.scene.with_terrain(|t| EyeLight::at_eyes(t, &frame, 3));
        assert_eq!(
            light,
            EyeLight {
                level: 4,
                ambient: 0.0
            }
        );
        // Where the tick began, the sky's 15 less the 3 it lacks now.
        frame.player.position = frame.player.old_position;
        let light = w.scene.with_terrain(|t| EyeLight::at_eyes(t, &frame, 3));
        assert_eq!(light.level, 12);
    }

    #[test]
    fn inventory_preview_matches_survival_and_creative_boxes() {
        use ruthenium_sim::menu::Kind;
        use ruthenium_sim::menu::creative::CreativeView;
        use ruthenium_sim::menu::screen;

        let make = |kind, iw, ih, creative| ContainerView {
            serial: 0,
            kind,
            title: None,
            image_width: iw,
            image_height: ih,
            slots: Vec::new(),
            stacks: Vec::new(),
            carried: Stack::empty(),
            screen: screen::View {
                left: 0,
                top: 0,
                hovered: None,
                quick_craft: None,
            },
            data: Vec::new(),
            work: None,
            cooldowns: Vec::new(),
            creative,
            station: None,
            tooltip: None,
            recipe_book: None,
        };

        // Survival inventory: 176x166 centered in 480x270 -> left=152, top=52.
        let inv = make(Kind::Inventory, 176, 166, None);
        let p = inventory_preview(&inv, 480, 270, (200.5, 90.25)).unwrap();
        assert_eq!(p.rect, [152 + 26, 52 + 8, 152 + 75, 52 + 78]);
        assert_eq!(p.size, 30.0);
        assert_eq!(p.y_offset, 0.0625);
        assert_eq!(p.mouse, (200.5, 90.25));

        // Creative survival inventory tab: 195x136 centered in 480x270 -> left=142, top=67.
        let tab = |inventory_tab| {
            Arc::new(CreativeView {
                tabs: Vec::new(),
                selected: None,
                background: String::new(),
                title: None,
                search: None,
                scroller: None,
                inventory_tab,
            })
        };
        let creative_inv = make(Kind::Creative, 195, 136, Some(tab(true)));
        let p = inventory_preview(&creative_inv, 480, 270, (220.0, 95.0)).unwrap();
        assert_eq!(p.rect, [142 + 73, 67 + 6, 142 + 105, 67 + 49]);
        assert_eq!(p.size, 20.0);
        assert_eq!(p.y_offset, 0.0625);

        // Other creative tabs and other container kinds have no player preview.
        let creative_other = make(Kind::Creative, 195, 136, Some(tab(false)));
        assert_eq!(
            inventory_preview(&creative_other, 480, 270, (0.0, 0.0)),
            None
        );
        let chest = make(Kind::Chest(3), 176, 168, None);
        assert_eq!(inventory_preview(&chest, 480, 270, (0.0, 0.0)), None);
    }

    /// `EnchantmentScreen.extractBook`: the box at 14, 14 of the window, 38 by 31, and
    /// the book between the screen's last two ticks.
    #[test]
    fn the_enchanting_tables_book_is_in_its_box() {
        use ruthenium_sim::menu::{Kind, screen};
        use ruthenium_sim::session::{EnchantBook, StationView};

        let view = |kind, station| ContainerView {
            serial: 0,
            kind,
            title: None,
            image_width: 176,
            image_height: 166,
            slots: Vec::new(),
            stacks: Vec::new(),
            carried: Stack::empty(),
            screen: screen::View {
                left: 0,
                top: 0,
                hovered: None,
                quick_craft: None,
            },
            data: Vec::new(),
            work: None,
            cooldowns: Vec::new(),
            creative: None,
            station,
            tooltip: None,
            recipe_book: None,
        };
        let station = StationView {
            book: EnchantBook {
                flip: 1.5,
                o_flip: 1.0,
                open: 0.6,
                o_open: 0.4,
                ..EnchantBook::default()
            },
            ..StationView::default()
        };
        // 176 by 166 in 480 by 270: the window's corner is at 152, 52.
        let table = view(Kind::Enchantment, Some(station.clone()));
        let (rect, (open, flip)) = gui_book(&table, 480, 270, 0.25).unwrap();
        assert_eq!(rect, [166, 66, 204, 97]);
        assert!((open - 0.45).abs() < 1e-6 && (flip - 1.125).abs() < 1e-6);
        // Only the enchanting table's screen has one, and only with its state.
        assert_eq!(
            gui_book(&view(Kind::Enchantment, None), 480, 270, 0.0),
            None
        );
        assert_eq!(
            gui_book(&view(Kind::Lectern, Some(station)), 480, 270, 0.0),
            None
        );
    }

    #[test]
    fn mount_and_smithing_screens_draw_their_entities_in_vanillas_boxes() {
        use ruthenium_sim::menu::Kind;
        use ruthenium_sim::menu::mount::{Mount, MountState};
        use ruthenium_sim::menu::screen;
        use ruthenium_sim::menu::work::Station;

        let make = |kind, stacks| ContainerView {
            serial: 0,
            kind,
            title: None,
            image_width: 176,
            image_height: 166,
            slots: Vec::new(),
            stacks,
            carried: Stack::empty(),
            screen: screen::View {
                left: 0,
                top: 0,
                hovered: None,
                quick_craft: None,
            },
            data: Vec::new(),
            work: None,
            cooldowns: Vec::new(),
            creative: None,
            station: None,
            tooltip: None,
            recipe_book: None,
        };
        let state = MountState {
            alive: true,
            baby: false,
            tamed: true,
        };
        let mut horse = Mount::new("minecraft:horse", 70, 0, state, &Default::default()).unwrap();
        // 176x166 centred in 480x270: left 152, top 52. The pointer is taken whole.
        let mount = make(Kind::Mount(horse), Vec::new());
        assert_eq!(gui_entity_preview(&mount, 480, 270, (10.0, 10.0)), None);
        horse.entity_id = Some(42);
        let mount = make(Kind::Mount(horse), Vec::new());
        assert_eq!(
            gui_entity_preview(&mount, 480, 270, (200.75, 90.5)),
            Some(GuiEntityPreview::Mount {
                entity_id: 42,
                preview: InventoryPreview {
                    rect: [152 + 26, 52 + 18, 152 + 78, 52 + 70],
                    size: 17.0,
                    y_offset: 0.25,
                    mouse: (200.0, 90.0),
                },
            })
        );
        // The result is the fourth slot's stack (marked by its count here).
        let mut stacks = vec![Stack::empty(); 4];
        stacks[3].count = 7;
        let smithing = make(Kind::Station(Station::Smithing), stacks.clone());
        assert_eq!(
            gui_entity_preview(&smithing, 480, 270, (0.0, 0.0)),
            Some(GuiEntityPreview::Stand {
                rect: [152 + 121, 52 + 20, 152 + 161, 52 + 80],
                result: &stacks[3],
            })
        );
        // Other screens draw none.
        let anvil = make(Kind::Station(Station::Anvil), stacks);
        assert_eq!(gui_entity_preview(&anvil, 480, 270, (0.0, 0.0)), None);
        let inventory = make(Kind::Inventory, Vec::new());
        assert_eq!(gui_entity_preview(&inventory, 480, 270, (0.0, 0.0)), None);
    }

    #[test]
    fn vignette_tile_grid_skips_zero_interior_and_respects_halo() {
        // 256x256 vignette: outer 16-texel ring has RGB=128, interior is 0.
        let mut rgba = vec![0u8; 256 * 256 * 4];
        for y in 0..256 {
            for x in 0..256 {
                let border = !(16..240).contains(&x) || !(16..240).contains(&y);
                if border {
                    let at = (y * 256 + x) * 4;
                    rgba[at] = 128;
                    rgba[at + 1] = 128;
                    rgba[at + 2] = 128;
                    rgba[at + 3] = 255;
                }
            }
        }
        let image = SkyImage {
            width: 256,
            height: 256,
            rgba,
        };
        let tiles = vignette_tile_maxima(&image);
        // Deep interior cells must be 0; outer 4 cells (16 texels) + 1 bilinear halo cell must be 128.
        let mid = VIGNETTE_GRID / 2;
        assert_eq!(tiles[mid * VIGNETTE_GRID + mid], 0);
        assert_eq!(tiles[0], 128);
        assert_eq!(tiles[4 * VIGNETTE_GRID + 4], 128);
        assert_eq!(tiles[5 * VIGNETTE_GRID + 5], 0);
        let mut quads = Vec::new();
        build_vignette_quads(&tiles, 640.0, 360.0, 0xFFFF_FFFF, 7, &mut quads);
        // Empty interior spans 26x26 cells (>65% of area), emitted as 4 border quads.
        assert_eq!(quads.len(), 4);
        let covered_area: f32 = quads
            .iter()
            .map(|q| (q.rect[2] - q.rect[0]) * (q.rect[3] - q.rect[1]))
            .sum();
        assert!(covered_area < 640.0 * 360.0 * 0.40);
        // Zero darkness emits nothing.
        build_vignette_quads(&tiles, 640.0, 360.0, 0xFF00_0000, 7, &mut quads);
        assert!(quads.is_empty());
    }
}

/// What of the HUD a draw puts down. Under a dialog vanilla draws the HUD, blurs it with
/// the world, then draws the dialog's screen (`GuiRenderer`'s "GUI before blur" and "GUI
/// after blur").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HudPart {
    All,
    /// Everything but a dialog's screen.
    UnderScreen,
    /// A dialog's screen alone.
    Screen,
}

/// The modules in Ruthenium's space look for one frame: their slabs and their words in
/// window pixels, and the glyph atlas texture the words are drawn from.
#[derive(Debug, Default)]
struct SpaceLayer {
    shapes: Vec<ruthenium_ui::modern::Shape>,
    glyphs: Vec<ruthenium_ui::text::GlyphQuad>,
    /// Its top layer, over the words (the HUD editor's label).
    top_shapes: Vec<ruthenium_ui::modern::Shape>,
    top_glyphs: Vec<ruthenium_ui::text::GlyphQuad>,
    atlas: Option<TextureId>,
}

impl SpaceLayer {
    fn clear(&mut self) {
        self.shapes.clear();
        self.glyphs.clear();
        self.top_shapes.clear();
        self.top_glyphs.clear();
    }
}

/// Maximum number of persistent hotbar slots cached in [`HotbarAtlas`] (9 hotbar + off-hand).
const HOTBAR_ATLAS_SLOTS: usize = 10;
/// Size of one cached hotbar item cell in GUI units (16×16 item box + 2 GUI units of
/// padding on each side so 3D isometric blocks never clip at cell boundaries).
const HOTBAR_CELL_GUI: i32 = 20;
const HOTBAR_CELL_PAD: i32 = 2;

/// Visual identity key for a hotbar stack (ignores count & stack identity so mining or
/// picking up items of the same type does not invalidate the cached slot).
#[derive(Debug, Clone)]
struct HotbarSlotKey {
    item: i32,
    patch: Arc<ComponentPatch>,
}

impl HotbarSlotKey {
    fn from_stack(stack: &Stack) -> Self {
        Self {
            item: stack.item,
            patch: stack.patch.clone(),
        }
    }

    fn matches(&self, stack: &Stack) -> bool {
        self.item == stack.item
            && (Arc::ptr_eq(&self.patch, &stack.patch) || self.patch == stack.patch)
    }
}

/// Cache state for one hotbar slot inside [`HotbarAtlas`].
#[derive(Debug, Default)]
enum HotbarSlotState {
    #[default]
    Empty,
    /// Static opaque/cutout item rendered into the atlas (or queued to bake this frame).
    Cached {
        key: HotbarSlotKey,
        items: GuiItems,
    },
    /// Dynamic, translucent, glinting, or animated item drawn live while unchanged.
    Uncacheable {
        key: HotbarSlotKey,
    },
}

/// Persistent off-screen atlas holding baked 2D snapshots of static hotbar item models
/// at the current GUI scale. On steady frames every cached hotbar slot is drawn as a
/// single textured GUI quad instead of re-rasterising 3D item geometry with depth.
#[derive(Debug)]
struct HotbarAtlas {
    target: TextureId,
    depth: DepthTarget,
    format: vk::Format,
    scale: u32,
    width: u32,
    height: u32,
    lightmap_max: u32,
    skins_rev: u64,
    glint_visible: bool,
    slots: [HotbarSlotState; HOTBAR_ATLAS_SLOTS],
    /// At least one cached slot changed and the atlas must be re-baked before sampling.
    dirty: bool,
    /// True once `target` has been rendered at least once (`SHADER_READ_ONLY_OPTIMAL`).
    baked: bool,
}

impl HotbarAtlas {
    fn invalidate_slots(&mut self) {
        for slot in &mut self.slots {
            *slot = HotbarSlotState::Empty;
        }
        self.dirty = false;
        self.baked = false;
    }
}

/// See the module docs.
#[derive(Debug)]
pub(crate) struct Hud {
    /// The GUI atlas until its upload has been started, then its texture and where the
    /// HUD's sprites are in it.
    waiting: Option<Atlas>,
    atlas: Option<(TextureId, HudSprites)>,
    /// The vignette's picture, until it is staged and after, and how dark it is.
    vignette_waiting: Option<SkyImage>,
    vignette_picture: Option<TextureId>,
    /// True when the uploaded vignette image is grayscale (`R == G == B`) and stored as
    /// `R8_UNORM` (drawn via `PipelineId::VignetteGray` / `Blend::DarkenAlpha`).
    vignette_grayscale: bool,
    vignette_tiles: [u8; VIGNETTE_GRID * VIGNETTE_GRID],
    vignette: Vignette,
    /// Coalesced quads covering only the active vignette border cells, cached across frames
    /// while `(colour, width, height, texture)` is unchanged.
    vignette_quads: Vec<Quad>,
    vignette_key: Option<(u32, u32, u32, u32)>,
    vignette_active: bool,
    /// The camera overlays over it: the scope, what is worn, frost, a portal, Nausea.
    camera_overlays: crate::camera_overlays::CameraOverlays,
    layout: HudLayout,
    health: HudHealth,
    memory: HudMemory,
    /// The key bindings the kept lines were laid out with.
    keys_seen: Option<Arc<BoundKeys>>,
    /// The quads over the items, with the texts and faces between them, and how many of
    /// them are glyphs'.
    over: Vec<Quad>,
    glyphs: u32,
    /// The GUI scale the frame is laid out for; 0 while there is nothing to draw.
    scale: u32,
    stats: HudStats,
    /// The HUD's items, drawn under a container screen.
    items: GuiItems,
    /// Persistent off-screen atlas of static hotbar item snapshots, scratch list of live
    /// (uncached/popping/dynamic) hotbar items, and quads sampling the baked atlas slots.
    hotbar_atlas: Option<HotbarAtlas>,
    live_hud_items: Vec<HudItem>,
    hotbar_atlas_quads: Vec<Quad>,
    /// The container screens' pictures, until staged, then their textures by name.
    containers_waiting: Vec<(String, SkyImage)>,
    containers: Vec<(String, TextureId)>,
    /// Resource stack for lazy on-demand container/advancement background decoding,
    /// names requested by open screens, and names absent from the active packs.
    resources: Option<std::sync::Arc<ruthenium_assets::Resources>>,
    containers_wanted: std::cell::RefCell<Vec<String>>,
    containers_missing: Vec<String>,
    /// The container screen over the HUD this frame: its layout, its stacks, its items,
    /// and the quads over them with how many are glyphs'.
    screen: Option<Box<Screen>>,
    /// A dialog's screen over all of it, as the client laid it out
    /// ([`crate::Renderer::dialog_frame`]), and its layers' quads and items.
    dialog: DialogLayers,
    dialog_drawn: Vec<DialogPiece>,
    /// The dialog was gathered without a world this frame (during the configuration):
    /// it is drawn alone, over the menus' background, without its items.
    dialog_alone: bool,
    /// What the client lays out over the HUD for the next frame
    /// ([`crate::Renderer::hud_extras`]): each frame's [`Self::gather`] takes them.
    extras: HudExtras,
    /// The modules in Ruthenium's space look, as the client drew them for the next
    /// frame ([`crate::Renderer::hud_space`]), and this frame's: each frame's
    /// [`Self::gather`] takes them.
    space_next: SpaceLayer,
    space: SpaceLayer,
    /// The items a menu shows over the world ([`crate::Renderer::set_menu_items`]), and
    /// this frame's, gathered by the rectangles they are cut to.
    menu: Vec<MenuItem>,
    menu_drawn: Vec<([i32; 4], GuiItems)>,
    /// Whether the enchanting table screen's book is drawn (a development switch: it is).
    gui_book_shown: bool,
    /// Container screens draw their entities beside the slots, the mount and the
    /// smithing table's armour stand (a dev flag turns them off).
    gui_entity_shown: bool,
    /// The maps' pictures on the GPU (`MapTextureManager`): each map's id, texture and
    /// the version of its colours it shows, all of the level's maps of `map_store`.
    map_textures: Vec<(i32, TextureId, u64)>,
    map_store: u64,
    /// This frame's pictures ready to draw: the map's id and the texture's index.
    map_ready: Vec<(i32, u32)>,
    /// The decorations' sprites, and whether maps are drawn at all (`--map-pictures`).
    map_decorations: Option<ruthenium_ui::hud::MapDecorationSprites>,
    map_pictures: bool,
    /// F3 + F4's game mode switcher, while it is open.
    game_mode_switcher: Option<ruthenium_ui::hud::GameModeSwitcherView>,
}

/// An item a menu shows over the world: the stack, the square it fills (pixels from the
/// window's top left: its corner and side) and the pixels it is cut to (`x0, y0, x1, y1`).
#[derive(Debug, Clone)]
pub struct MenuItem {
    pub stack: Stack,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub clip: [i32; 4],
}

/// One layer of a dialog's screen, made ready to draw: the quads under its items, its
/// items, and the quads over them (clipped to its scissor).
#[derive(Debug, Default)]
struct DialogPiece {
    under: Vec<Quad>,
    items: GuiItems,
    has_items: bool,
    over: Vec<Quad>,
    glyphs: u32,
}

fn clipped(quads: &[Quad], clip: Option<[i32; 4]>, out: &mut Vec<Quad>) {
    match clip {
        None => out.extend_from_slice(quads),
        Some(c) => out.extend(
            quads
                .iter()
                .filter_map(|q| ruthenium_ui::hud::dialog::clip_quad(q, c)),
        ),
    }
}

/// A container screen as laid out for a frame.
#[derive(Debug, Default)]
struct Screen {
    layout: HudLayout,
    memory: HudMemory,
    stacks: Vec<Stack>,
    player: GuiPlayer,
    /// The enchanting table's book, drawn as the player preview is.
    gui_book: GuiPlayer,
    /// The entity drawn beside the slots of a mount's or a smithing table's screen.
    gui_entity: GuiPlayer,
    /// A loom's banner result.
    gui_banner: GuiBanner,
    /// What lies under the items: the layout's quads there with its labels among them.
    under: Vec<Quad>,
    under_glyphs: u32,
    items: GuiItems,
    over: Vec<Quad>,
    glyphs: u32,
    /// What is drawn over all of that (`nextStratum`): the stack on the cursor and
    /// the tooltips, with their items and their quads over them.
    front: HudLayout,
    front_items: GuiItems,
    front_over: Vec<Quad>,
    front_glyphs: u32,
    shown: bool,
}

/// The enchanting table screen's book: its box (GUI units) and how far it is open and
/// turned, `partial` of the way from the screen's last tick to its next
/// (`EnchantmentScreen.extractBook`); nothing for another screen.
fn gui_book(
    view: &ContainerView,
    width: i32,
    height: i32,
    partial: f32,
) -> Option<([i32; 4], (f32, f32))> {
    if view.kind != ruthenium_sim::menu::Kind::Enchantment {
        return None;
    }
    let book = view.station.as_ref()?.book;
    let left = (width - view.image_width) / 2;
    let top = (height - view.image_height) / 2;
    let [x0, y0, x1, y1] = crate::block_entity::book::GUI_BOX;
    Some(([left + x0, top + y0, left + x1, top + y1], book.at(partial)))
}

/// The renderer's banner patterns' pictures, for a loom's pattern buttons.
struct GuiBannerPictures<'a> {
    models: &'a BlockEntityRenderer,
    textures: &'a TextureTable,
}

impl std::fmt::Debug for GuiBannerPictures<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GuiBannerPictures")
    }
}

impl ruthenium_ui::hud::GuiBannerPictures for GuiBannerPictures<'_> {
    fn gui_banner_pattern(&self, asset: &str) -> Option<u32> {
        self.models.gui_banner_pattern(asset, self.textures)
    }
}

/// The player preview box of a container screen (`InventoryScreen` and
/// `CreativeModeInventoryScreen`'s survival inventory tab), if it has one.
fn inventory_preview(
    view: &ContainerView,
    width: i32,
    height: i32,
    mouse: (f64, f64),
) -> Option<InventoryPreview> {
    // A recipe book beside the window moves it (`updateScreenPosition`); one over it
    // hides the player under it.
    let book = view.recipe_book.as_ref().map(|r| &r.book);
    if book.is_some_and(|b| b.visible && b.narrow) {
        return None;
    }
    let left = match book {
        Some(_) => view.screen.left,
        None => (width - view.image_width) / 2,
    };
    let top = (height - view.image_height) / 2;
    let (rect, size) = match view.kind {
        ruthenium_sim::menu::Kind::Inventory => ([left + 26, top + 8, left + 75, top + 78], 30.0),
        ruthenium_sim::menu::Kind::Creative
            if view.creative.as_ref().is_some_and(|c| c.inventory_tab) =>
        {
            ([left + 73, top + 6, left + 105, top + 49], 20.0)
        }
        _ => return None,
    };
    Some(InventoryPreview {
        rect,
        size,
        y_offset: 0.0625,
        mouse: (mouse.0 as f32, mouse.1 as f32),
    })
}

/// An entity a container screen draws beside its slots, other than the inventory's
/// player (both through `GuiEntityRenderer`).
#[derive(Debug, PartialEq)]
enum GuiEntityPreview<'a> {
    /// `AbstractMountInventoryScreen`: the mount, turned after the pointer
    /// (`extractEntityInInventoryFollowsMouse` with size 17 and offset 0.25).
    Mount {
        entity_id: i32,
        preview: InventoryPreview,
    },
    /// `SmithingScreen`: the armour stand in its box, with the result on it.
    Stand { rect: [i32; 4], result: &'a Stack },
}

/// What a container screen draws of an entity other than the player beside its slots,
/// if anything. `mouse` is the pointer in GUI units, which the screen takes whole
/// (`Gui`'s `(int)getScaledXPos`).
fn gui_entity_preview(
    view: &ContainerView,
    width: i32,
    height: i32,
    mouse: (f64, f64),
) -> Option<GuiEntityPreview<'_>> {
    use ruthenium_sim::menu::Kind;
    use ruthenium_sim::menu::work::Station;
    let left = (width - view.image_width) / 2;
    let top = (height - view.image_height) / 2;
    match view.kind {
        Kind::Mount(m) => Some(GuiEntityPreview::Mount {
            entity_id: m.entity_id?,
            preview: InventoryPreview {
                rect: [left + 26, top + 18, left + 78, top + 70],
                size: 17.0,
                y_offset: 0.25,
                mouse: (mouse.0 as i32 as f32, mouse.1 as i32 as f32),
            },
        }),
        Kind::Station(Station::Smithing) => Some(GuiEntityPreview::Stand {
            rect: [left + 121, top + 20, left + 161, top + 80],
            result: view.stacks.get(3)?,
        }),
        _ => None,
    }
}

impl Hud {
    /// A HUD of the sprites of the GUI's atlas, which [`Self::stage`] sends to the GPU.
    pub fn new(
        atlas: Atlas,
        vignette: Option<SkyImage>,
        containers: Vec<(String, SkyImage)>,
    ) -> Hud {
        Hud {
            waiting: Some(atlas),
            atlas: None,
            vignette_waiting: vignette,
            vignette_picture: None,
            vignette_grayscale: false,
            vignette_tiles: [255; VIGNETTE_GRID * VIGNETTE_GRID],
            // As dark as it gets, until the first ticks in a level.
            vignette: Vignette {
                darkness: 1.0,
                at: None,
            },
            vignette_quads: Vec::new(),
            vignette_key: None,
            vignette_active: false,
            camera_overlays: crate::camera_overlays::CameraOverlays::new(),
            layout: HudLayout::new(),
            health: HudHealth::default(),
            memory: HudMemory::default(),
            keys_seen: None,
            over: Vec::new(),
            glyphs: 0,
            scale: 0,
            stats: HudStats::default(),
            items: GuiItems::default(),
            hotbar_atlas: None,
            live_hud_items: Vec::new(),
            hotbar_atlas_quads: Vec::new(),
            containers_waiting: containers,
            containers: Vec::new(),
            resources: None,
            containers_wanted: std::cell::RefCell::new(Vec::new()),
            containers_missing: Vec::new(),
            screen: None,
            dialog: DialogLayers::default(),
            dialog_drawn: Vec::new(),
            dialog_alone: false,
            extras: HudExtras::new(),
            space_next: SpaceLayer::default(),
            space: SpaceLayer::default(),
            menu: Vec::new(),
            menu_drawn: Vec::new(),
            gui_book_shown: true,
            gui_entity_shown: true,
            map_textures: Vec::new(),
            map_store: 0,
            map_ready: Vec::new(),
            map_decorations: None,
            map_pictures: true,
            game_mode_switcher: None,
        }
    }

    /// F3 + F4's game mode switcher for this frame (`None`: it is not open).
    pub fn game_mode_switcher_set(
        &mut self,
        view: Option<&ruthenium_ui::hud::GameModeSwitcherView>,
    ) {
        if self.game_mode_switcher.as_ref() != view {
            self.game_mode_switcher = view.cloned();
        }
    }

    /// The map decorations' sprites a map in a GUI is drawn with.
    pub fn map_decorations_set(
        &mut self,
        sprites: Option<ruthenium_ui::hud::MapDecorationSprites>,
    ) {
        self.map_decorations = sprites;
    }

    /// `MapTextureManager.prepareMapTexture` for the map a container screen shows
    /// (`shown`): its picture is made the first time, and made again whole when its
    /// colours changed (`MapInstance.updateTextureIfNeeded`); the pictures go with the
    /// level's maps (`resetData`). `on`: whether maps are drawn at all. Before the
    /// frame's `UploadRing::record`.
    pub fn map_stage(
        &mut self,
        maps: &ruthenium_sim::map::MapsView,
        shown: Option<i32>,
        on: bool,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
    ) {
        self.map_pictures = on;
        if maps.store != self.map_store {
            for (_, t, _) in self.map_textures.drain(..) {
                textures.destroy(t);
            }
            self.map_store = maps.store;
        }
        let Some((id, data)) = shown
            .filter(|_| on)
            .and_then(|id| Some((id, maps.get(id)?)))
        else {
            return;
        };
        let side = ruthenium_sim::map::MAP_SIZE as u32;
        match self.map_textures.iter_mut().find(|(m, ..)| *m == id) {
            Some((_, t, version)) => {
                if *version == data.version || !textures.is_ready(*t) {
                    return;
                }
                let region = ruthenium_gpu::ImageRegion {
                    mip: 0,
                    x: 0,
                    y: 0,
                    width: side,
                    height: side,
                };
                // (A full ring: next frame.)
                if textures
                    .update(uploads, *t, &[(region, &data.rgba())])
                    .is_ok()
                {
                    *version = data.version;
                }
            }
            None => {
                let made = textures.create_with(
                    uploads,
                    TextureDesc::rgba8(side, side),
                    &[&data.rgba()],
                    Arrival::NextFrame,
                );
                if let Ok(t) = made {
                    self.map_textures.push((id, t, data.version));
                }
            }
        }
    }

    /// Whether the enchanting table screen's book is drawn (`--gui-book`).
    pub(crate) fn set_gui_book_shown(&mut self, on: bool) {
        self.gui_book_shown = on;
    }

    /// The game's language changed: the text it keeps laid out is laid out again.
    pub fn forget_text(&mut self) {
        self.keys_seen = None;
    }

    /// Whether container screens draw the mount and the smithing table's armour stand
    /// beside their slots (they do unless said otherwise).
    pub fn set_gui_entities(&mut self, on: bool) {
        self.gui_entity_shown = on;
    }

    /// The items a menu shows over the world from the next frame on.
    pub fn set_menu_items(&mut self, items: Vec<MenuItem>) {
        self.menu = items;
    }

    /// Whether this frame gathered items a menu shows.
    pub fn has_menu_items(&self) -> bool {
        !self.menu_drawn.is_empty()
    }

    /// Gathers the items a menu shows (`menu`) into `drawn`, by the rectangles they are
    /// cut to.
    fn gather_menu(
        menu: &[MenuItem],
        drawn: &mut Vec<([i32; 4], GuiItems)>,
        models: &mut BlockEntityRenderer,
        block_atlas: TextureId,
        textures: &TextureTable,
    ) {
        drawn.clear();
        let mut from = 0;
        while from < menu.len() {
            let clip = menu[from].clip;
            let to = menu[from..]
                .iter()
                .position(|m| m.clip != clip)
                .map_or(menu.len(), |k| from + k);
            let items: Vec<ruthenium_ui::hud::ExtraItem> = menu[from..to]
                .iter()
                .map(|m| ruthenium_ui::hud::ExtraItem {
                    stack: m.stack.clone(),
                    x: m.x,
                    y: m.y,
                    scale: m.size / 16.0,
                    at: 0,
                    opacity: None,
                })
                .collect();
            models.gather_extra_items(&items, 1.0, block_atlas, textures);
            drawn.push((clip, models.take_gui_items()));
            from = to;
        }
    }

    /// Draws the items a menu shows, as this frame gathered them, into `pass` (which has
    /// a depth attachment), each cut to its rectangle.
    ///
    /// # Safety
    /// As [`Self::draw`].
    pub unsafe fn draw_menu_items(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        size: [f32; 2],
        models: &mut BlockEntityRenderer,
        shared: Option<(TextureId, (vk::Buffer, u64))>,
    ) {
        let Some((lightmap, indices)) = shared else {
            return;
        };
        for (clip, items) in std::mem::take(&mut self.menu_drawn) {
            if !pass.set_scissor(clip) {
                continue;
            }
            // Among themselves the items' faces hide each other; nothing else does.
            pass.clear_depth();
            models.put_gui_items(items);
            // SAFETY: the caller's.
            unsafe { models.draw_gui_items(pass, frame_data, size, lightmap, indices) };
        }
        pass.reset_scissor();
    }

    /// The next frame's extras, to fill.
    pub fn extras_mut(&mut self) -> &mut HudExtras {
        &mut self.extras
    }

    /// The next frame's modules in the space look: `shapes[0]` (their slabs) go under the
    /// HUD's own parts, `glyphs[0]` (their words, from the glyph atlas texture `atlas`)
    /// over all of the HUD, and the top layer's `shapes[1]` then `glyphs[1]` over those;
    /// all under a container screen. In window pixels.
    pub fn set_space(
        &mut self,
        shapes: [&[ruthenium_ui::modern::Shape]; 2],
        glyphs: [&[ruthenium_ui::text::GlyphQuad]; 2],
        atlas: TextureId,
    ) {
        let next = &mut self.space_next;
        next.clear();
        next.shapes.extend_from_slice(shapes[0]);
        next.glyphs.extend_from_slice(glyphs[0]);
        next.top_shapes.extend_from_slice(shapes[1]);
        next.top_glyphs.extend_from_slice(glyphs[1]);
        next.atlas = Some(atlas);
    }

    /// Whether a dialog's screen was laid out for this frame.
    pub fn dialog_shown(&self) -> bool {
        self.dialog.shown
    }

    /// How far the dialog's screen laid out for this frame blurs what is under it
    /// (Menu Background Blur), 0 if none shows.
    pub fn dialog_blur(&self) -> u32 {
        if self.dialog.shown {
            self.dialog.blur
        } else {
            0
        }
    }

    /// The dialog's layers without a world (the configuration): their quads only.
    pub fn gather_dialog_alone(
        &mut self,
        models: &mut BlockEntityRenderer,
        textures: &TextureTable,
    ) {
        self.dialog_alone =
            self.dialog.shown && self.atlas.as_ref().is_some_and(|a| textures.is_ready(a.0));
        if !self.dialog_alone {
            return;
        }
        let n = self.dialog.layers().len();
        self.dialog_drawn.resize_with(n, DialogPiece::default);
        for (i, layer) in self.dialog.layers().iter().enumerate() {
            let piece = &mut self.dialog_drawn[i];
            piece.under.clear();
            clipped(layer.layout.under.quads(), layer.clip, &mut piece.under);
            piece.has_items = false;
            let mut over = Vec::new();
            piece.glyphs = models.gui_over(&layer.layout, textures, &mut over);
            piece.over.clear();
            clipped(&over, layer.clip, &mut piece.over);
        }
    }

    /// Draws a dialog gathered alone into `pass` (no depth attachment), on a target of
    /// `size` pixels.
    ///
    /// # Safety
    /// As [`Self::draw`]; the frame's uploads have been recorded.
    pub unsafe fn draw_dialog_alone(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        size: [f32; 2],
    ) {
        if !std::mem::take(&mut self.dialog_alone) || self.dialog.size[0] <= 0 {
            return;
        }
        let scale = (size[0] / self.dialog.size[0] as f32).round();
        for piece in &self.dialog_drawn {
            for quads in [&piece.under, &piece.over] {
                if quads.is_empty() {
                    continue;
                }
                let Some((first, bytes)) = frame_data.alloc(quads.len() as u32, gui::QUAD_BYTES)
                else {
                    return;
                };
                gui::write_quads(quads, bytes);
                let mut push = [0u8; 16];
                push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                push[8..12].copy_from_slice(&scale.to_ne_bytes());
                push[12..16].copy_from_slice(&first.to_ne_bytes());
                // SAFETY: the GUI pipeline of a pass without depth, its push constants as
                // gui.vert declares them; the quads were just written.
                unsafe { pass.draw(PipelineId::Gui.index(), &push, 6, quads.len() as u32) };
            }
        }
    }

    /// Attaches the active resource stack so container and advancement backgrounds can be
    /// decoded and uploaded lazily on first open rather than eagerly on world join.
    pub fn with_resources(
        mut self,
        resources: Option<std::sync::Arc<ruthenium_assets::Resources>>,
    ) -> Self {
        self.resources = resources;
        self
    }

    fn container_texture(&self, name: &str, textures: &TextureTable) -> Option<u32> {
        if let Some((_, t)) = self.containers.iter().find(|(n, _)| n == name) {
            return textures.is_ready(*t).then_some(t.index());
        }
        if self.resources.is_some() && !self.containers_missing.iter().any(|n| n == name) {
            let mut wanted = self.containers_wanted.borrow_mut();
            if !wanted.iter().any(|n| n == name) {
                wanted.push(name.to_owned());
            }
        }
        None
    }

    /// What a dialog's or book's screen is drawn with, once the GUI atlas is there: its
    /// sprites, its layers to fill, the in-world menu background's texture, the book's
    /// texture (`textures/gui/book.png`), and the active Nick Hider swap.
    #[allow(clippy::type_complexity)]
    pub fn dialog_parts(
        &mut self,
        textures: &TextureTable,
    ) -> Option<(
        &HudSprites,
        &mut DialogLayers,
        Option<u32>,
        Option<u32>,
        Option<&ruthenium_protocol::text::nick::NickSwap>,
    )> {
        let background = self.container_texture(ruthenium_ui::hud::MENU_BACKGROUND, textures);
        let book_texture = self.container_texture("book", textures);
        let (_, sprites) = self.atlas.as_ref().filter(|a| textures.is_ready(a.0))?;
        Some((
            sprites,
            &mut self.dialog,
            background,
            book_texture,
            self.memory.nick(),
        ))
    }

    /// Clears the dialog/book/toast layer buffers without resolving advancement textures or
    /// key bindings, for frames where no dialog or book screen is open.
    pub fn clear_dialog_layers(&mut self) {
        self.dialog.begin();
    }

    /// The advancements screen's pictures, those there are
    /// ([`ruthenium_ui::hud::advancements::ADVANCEMENT_PICTURES`]).
    pub fn advancement_textures(
        &self,
        textures: &TextureTable,
    ) -> ruthenium_ui::hud::advancements::AdvancementTextures {
        use ruthenium_ui::hud::advancements::ADVANCEMENT_PICTURES;
        let mut out = ruthenium_ui::hud::advancements::AdvancementTextures::default();
        for name in ADVANCEMENT_PICTURES {
            let Some(idx) = self.container_texture(name, textures) else {
                continue;
            };
            if name == ADVANCEMENT_PICTURES[0] {
                out.window = Some(idx);
            } else {
                out.backgrounds.push((name.to_owned(), idx));
            }
        }
        out
    }

    /// The dialog's layers made ready to draw: their items gathered, their texts made
    /// quads, all of it clipped to each layer's scissor.
    fn gather_dialog(
        &mut self,
        models: &mut BlockEntityRenderer,
        scale: f32,
        block_atlas: TextureId,
        textures: &TextureTable,
    ) {
        let n = if self.dialog.shown {
            self.dialog.layers().len()
        } else {
            0
        };
        self.dialog_drawn.resize_with(n, DialogPiece::default);
        for (i, layer) in self.dialog.layers().iter().enumerate() {
            let piece = &mut self.dialog_drawn[i];
            piece.under.clear();
            clipped(layer.layout.under.quads(), layer.clip, &mut piece.under);
            piece.has_items = !layer.layout.items.is_empty();
            if piece.has_items {
                models.gather_gui_items(
                    &layer.layout.items,
                    &self.dialog.stacks,
                    scale,
                    None,
                    block_atlas,
                    textures,
                );
                piece.items = models.take_gui_items();
            }
            let mut over = Vec::new();
            piece.glyphs = models.gui_over(&layer.layout, textures, &mut over);
            piece.over.clear();
            clipped(&over, layer.clip, &mut piece.over);
        }
    }

    /// Starts the GUI atlas on its way to the GPU once the ring has a stream to spare
    /// for it (it is too large to stage at once), and looks the HUD's sprites up in it:
    /// before the frame's `UploadRing::record`.
    pub fn stage(&mut self, textures: &mut TextureTable, uploads: &mut UploadRing) {
        if let Some(resources) = &self.resources {
            const MAX_CONTAINERS_PER_FRAME: usize = 4;
            let mut decoded = 0usize;
            let wanted = std::mem::take(&mut *self.containers_wanted.borrow_mut());
            let mut remaining = Vec::new();
            for name in wanted {
                if self.containers.iter().any(|(n, _)| n == &name)
                    || self.containers_waiting.iter().any(|(n, _)| n == &name)
                    || self.containers_missing.iter().any(|n| n == &name)
                {
                    continue;
                }
                if decoded >= MAX_CONTAINERS_PER_FRAME {
                    remaining.push(name);
                    continue;
                }
                decoded += 1;
                let path = ruthenium_ui::hud::background_path(&name);
                let img = ruthenium_assets::Id::parse(&path)
                    .and_then(|id| resources.get(&id))
                    .and_then(|r| r.image(4096).ok())
                    .map(|img| SkyImage {
                        width: img.width,
                        height: img.height,
                        rgba: img.to_rgba8(),
                    });
                match img {
                    Some(image) => self.containers_waiting.push((name, image)),
                    None => self.containers_missing.push(name),
                }
            }
            if !remaining.is_empty() {
                self.containers_wanted.borrow_mut().extend(remaining);
            }
        }
        while let Some((name, image)) = self.containers_waiting.pop() {
            let whole = image.rgba.len() == image.width as usize * image.height as usize * 4;
            if !whole {
                continue;
            }
            match textures.create_with(
                uploads,
                TextureDesc::rgba8(image.width, image.height),
                &[&image.rgba],
                Arrival::Background,
            ) {
                Ok(id) => self.containers.push((name, id)),
                Err(e) if e.try_again() => {
                    self.containers_waiting.push((name, image));
                    break;
                }
                Err(_) => {}
            }
        }
        self.camera_overlays.stage(textures, uploads);
        if let Some(image) = self.vignette_waiting.take() {
            let whole = image.rgba.len() == image.width as usize * image.height as usize * 4;
            if whole {
                let grayscale = image
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[0] == p[1] && p[1] == p[2]);
                let uploaded = if grayscale {
                    let gray: Vec<u8> = image.rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
                    let desc = TextureDesc {
                        width: image.width,
                        height: image.height,
                        mip_levels: 1,
                        format: vk::Format::R8_UNORM,
                    };
                    textures.create_with(uploads, desc, &[&gray], Arrival::Background)
                } else {
                    textures.create_with(
                        uploads,
                        TextureDesc::rgba8(image.width, image.height),
                        &[&image.rgba],
                        Arrival::Background,
                    )
                };
                match uploaded {
                    Ok(id) => {
                        self.vignette_tiles = vignette_tile_maxima(&image);
                        self.vignette_key = None;
                        self.vignette_grayscale = grayscale;
                        self.vignette_picture = Some(id);
                    }
                    Err(e) if e.try_again() => self.vignette_waiting = Some(image),
                    Err(_) => {}
                }
            }
        }
        let Some(atlas) = self.waiting.take() else {
            return;
        };
        let Some(level) = atlas.levels.first() else {
            return;
        };
        let id = match textures.create(TextureDesc::rgba8(atlas.width, atlas.height)) {
            Ok(id) => id,
            Err(e) => {
                if e.try_again() {
                    self.waiting = Some(atlas);
                }
                return;
            }
        };
        if let Err(e) = textures.stream(uploads, id, vec![level.to_rgba8()]) {
            textures.destroy(id);
            if e.try_again() {
                self.waiting = Some(atlas);
            }
            return;
        }
        let mut sprites = HudSprites::new(&Sprites::from_atlas(&atlas, id.index()));
        sprites.saturation_set_rim(ruthenium_ui::hud::SaturationRim::from_atlas(&atlas));
        self.atlas = Some((id, sprites));
    }

    pub fn stats(&self) -> HudStats {
        self.stats
    }

    /// Carries what the HUD counts over time (how dark the vignette is, the hearts'
    /// state) over from the HUD it replaces.
    pub fn continue_from(&mut self, old: &Hud) {
        self.vignette = old.vignette;
        self.health = old.health;
        self.camera_overlays.continue_from(&old.camera_overlays);
    }

    /// Nick Hider's swap of the player's own name in every text the HUD and its screens
    /// lay out, or none.
    pub fn nick_set(&mut self, nick: Option<&ruthenium_protocol::text::nick::NickSwap>) {
        self.memory.nick_set(nick);
        if let Some(s) = &mut self.screen {
            s.memory.nick_set(nick);
        }
    }

    /// Destroys its textures (a resource reload makes a new HUD) and returns any
    /// off-screen depth target so the renderer can retire it on the frame timeline.
    pub fn destroy(self, textures: &mut TextureTable) -> Option<DepthTarget> {
        self.camera_overlays.destroy(textures);
        let atlas_depth = self.hotbar_atlas.map(|a| {
            textures.destroy(a.target);
            a.depth
        });
        let ids = self
            .atlas
            .map(|(id, _)| id)
            .into_iter()
            .chain(self.vignette_picture)
            .chain(self.containers.into_iter().map(|(_, id)| id))
            .chain(self.map_textures.into_iter().map(|(_, id, _)| id));
        for id in ids {
            textures.destroy(id);
        }
        atlas_depth
    }

    /// How the chat screen's chat was last drawn.
    pub fn chat_shown(&self) -> Option<&ChatShown> {
        self.layout.chat_shown.as_ref()
    }

    /// How large the game's parts that modules move were last laid out.
    pub fn parts_shown(&self) -> ruthenium_ui::hud::PartsShown {
        self.layout.parts_shown
    }

    /// No HUD this frame, unless [`Self::gather`] says otherwise.
    pub fn begin(&mut self) {
        self.menu_drawn.clear();
        self.hotbar_atlas_quads.clear();
        self.scale = 0;
        self.vignette_active = false;
        self.camera_overlays.drawn.clear();
        self.stats = HudStats::default();
    }

    /// Ensures the persistent hotbar item atlas target exists at the current GUI scale and
    /// swapchain format. Must be called before `TextureTable::begin_frame` so any newly
    /// created target is bound in this frame's descriptor set.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_hotbar_atlas(
        &mut self,
        gpu: &Arc<Gpu>,
        format: vk::Format,
        size: [u32; 2],
        params: &HudParams,
        textures: &mut TextureTable,
        retired_depths: &mut Vec<(u64, DepthTarget)>,
        last_frame: u64,
    ) {
        let scale = GuiScale::new(size[0], size[1], params.gui_scale, params.force_unicode).scale;
        if scale == 0 {
            return;
        }
        if self
            .hotbar_atlas
            .as_ref()
            .is_some_and(|a| a.scale == scale && a.format == format)
        {
            return;
        }
        if let Some(old) = self.hotbar_atlas.take() {
            textures.destroy(old.target);
            retired_depths.push((last_frame.saturating_sub(1), old.depth));
        }
        let width = (HOTBAR_ATLAS_SLOTS as u32) * (HOTBAR_CELL_GUI as u32) * scale;
        let height = (HOTBAR_CELL_GUI as u32) * scale;
        let extent = vk::Extent2D { width, height };
        let Ok(target) = textures.create_target(format, extent) else {
            return;
        };
        let Ok(depth) = DepthTarget::new_transient(gpu.clone(), extent) else {
            textures.destroy(target);
            return;
        };
        self.hotbar_atlas = Some(HotbarAtlas {
            target,
            depth,
            format,
            scale,
            width,
            height,
            lightmap_max: 0,
            skins_rev: 0,
            glint_visible: false,
            slots: std::array::from_fn(|_| HotbarSlotState::Empty),
            dirty: false,
            baked: false,
        });
    }

    /// Re-bakes cached static hotbar items into the persistent off-screen atlas whenever
    /// any cached slot changed. No-op on steady frames.
    pub fn bake_hotbar_atlas(
        &mut self,
        encoder: &mut Encoder<'_>,
        pipelines: &Pipelines,
        textures: &TextureTable,
        frame_data: &mut FrameData,
        models: &mut BlockEntityRenderer,
        shared: Option<(TextureId, (vk::Buffer, u64))>,
    ) {
        let Some(atlas) = self.hotbar_atlas.as_mut() else {
            return;
        };
        if !atlas.dirty {
            return;
        }
        let Some((lightmap, indices)) = shared else {
            return;
        };
        if pipelines.format() != atlas.format {
            return;
        }
        let atlas_size = [atlas.width as f32, atlas.height as f32];
        let cell_px = HOTBAR_CELL_GUI * (atlas.scale as i32);
        let mut pass = encoder.texture_pass_with_depth(
            pipelines,
            textures,
            atlas.target,
            &atlas.depth,
            [0.0; 4],
            false,
        );
        for (slot_idx, state) in atlas.slots.iter_mut().enumerate() {
            let HotbarSlotState::Cached { items, .. } = state else {
                continue;
            };
            let x0 = slot_idx as i32 * cell_px;
            if !pass.set_scissor([x0, 0, x0 + cell_px, cell_px]) {
                continue;
            }
            let slot_items = std::mem::take(items);
            models.put_gui_items(slot_items);
            // SAFETY: off-screen pass has matching colour+depth targets, `lightmap` and
            // `indices` are ready, and uploads were recorded before this pass.
            unsafe {
                models.draw_gui_items(&mut pass, frame_data, atlas_size, lightmap, indices);
            }
            *items = models.take_gui_items();
        }
        pass.reset_scissor();
        pass.finish();
        atlas.dirty = false;
        atlas.baked = true;
    }

    /// The camera overlays' files wanted since the last call
    /// ([`crate::Renderer::camera_overlays_wanted`]).
    pub fn camera_overlays_wanted(&mut self) -> Vec<String> {
        self.camera_overlays.wanted()
    }

    /// The answer for one of them.
    pub fn camera_overlay_found(
        &mut self,
        path: &str,
        image: Option<crate::camera_overlays::OverlayImage>,
    ) {
        self.camera_overlays.found(path, image);
    }

    /// Whether the camera overlays are drawn (`--camera-overlays`).
    pub fn set_camera_overlays_shown(&mut self, on: bool) {
        self.camera_overlays.shown = on;
    }

    /// Lays out the frame's camera overlays (`Hud.extractCameraOverlays`), for a target
    /// of `size` pixels as [`Self::gather`] lays out the rest. `distortion` is the
    /// Distortion Effects option; `portal` the block atlas with the nether portal's
    /// sprite in it.
    #[allow(clippy::too_many_arguments)]
    pub fn gather_camera_overlays(
        &mut self,
        frame: &Frame,
        partial: f32,
        size: [u32; 2],
        params: &HudParams,
        distortion: f32,
        portal: Option<(TextureId, [f32; 4])>,
        textures: &TextureTable,
    ) {
        let scale = GuiScale::new(size[0], size[1], params.gui_scale, params.force_unicode);
        let gui = [scale.width as i32, scale.height as i32];
        (self.camera_overlays).gather(
            frame,
            partial,
            gui,
            params.millis,
            distortion,
            portal,
            textures,
        );
    }

    /// Lays out the frame's HUD for a target of `size` pixels and hands its items and
    /// its text to `models`, whose font the text is in; text that names a key binding
    /// shows its key in `keys`.
    #[allow(clippy::too_many_arguments)]
    pub fn gather(
        &mut self,
        frame: &Frame,
        partial: f32,
        size: [u32; 2],
        params: &HudParams,
        keys: &Arc<BoundKeys>,
        light: EyeLight,
        lightmap_max: u32,
        models: &mut BlockEntityRenderer,
        block_atlas: TextureId,
        textures: &TextureTable,
        chat: Option<&ChatInput>,
        container: Option<(&ContainerView, (f64, f64))>,
    ) {
        if let Some(s) = &mut self.screen {
            s.shown = false;
        }
        // (Whether or not it is drawn: `Hud.tick`.)
        self.vignette.update(frame.epoch, frame.ticks, light);
        // The space look's modules, as the client drew them for this frame (and only
        // where their words' atlas has arrived).
        std::mem::swap(&mut self.space, &mut self.space_next);
        self.space_next.clear();
        if !self.space.atlas.is_some_and(|a| textures.is_ready(a)) {
            self.space.glyphs.clear();
            self.space.top_glyphs.clear();
        }
        let Some((_, sprites)) = self.atlas.as_ref().filter(|a| textures.is_ready(a.0)) else {
            self.extras.clear();
            self.space.clear();
            return;
        };
        let scale = GuiScale::new(size[0], size[1], params.gui_scale, params.force_unicode);
        let view = HudView {
            hud: &frame.hud,
            partial,
            width: scale.width as i32,
            height: scale.height as i32,
            millis: params.millis,
            now: params.now,
            options: params.options,
            chat,
            extras: (!self.extras.is_empty()).then_some(&self.extras),
        };
        if !self
            .keys_seen
            .as_ref()
            .is_some_and(|k| Arc::ptr_eq(k, keys))
        {
            self.memory.forget_lines();
            self.keys_seen = Some(keys.clone());
        }
        let lang = WithKeys {
            lang: models.lang(),
            keys,
        };
        self.layout.build(
            sprites,
            models.font(),
            &lang,
            &view,
            &mut self.health,
            &mut self.memory,
        );
        // An item in use shows it in its slot too: the selected one, or the other hand's.
        let r = &frame.player.first_person;
        let using = r.using.map(|off_hand| {
            let slot = if off_hand {
                OFF_HAND
            } else {
                usize::try_from(frame.hud.selected).unwrap_or(0)
            };
            let ticks = r.use_duration[usize::from(off_hand)] - r.use_remaining;
            (slot, ticks, r.use_remaining)
        });
        self.hotbar_atlas_quads.clear();
        self.live_hud_items.clear();
        let skins_rev = models.skins_revision();
        let glint_visible = models.glint_visible();
        if let Some(atlas) = self.hotbar_atlas.as_mut().filter(|a| a.scale == scale.scale) {
            if atlas.lightmap_max != lightmap_max
                || atlas.skins_rev != skins_rev
                || atlas.glint_visible != glint_visible
            {
                atlas.invalidate_slots();
                atlas.lightmap_max = lightmap_max;
                atlas.skins_rev = skins_rev;
                atlas.glint_visible = glint_visible;
            }
            let tex_idx = atlas.target.index();
            let inv_slots = 1.0 / HOTBAR_ATLAS_SLOTS as f32;
            let pad = HOTBAR_CELL_PAD as f32;
            let mut slot_seen = [false; HOTBAR_ATLAS_SLOTS];
            for item in &self.layout.items {
                let eligible = item.slot < HOTBAR_ATLAS_SLOTS
                    && item.squeeze.is_none()
                    && item.z == 0.0
                    && using.is_none_or(|(u, _, _)| u != item.slot);
                let Some(stack) = frame.hud.slots.get(item.slot).filter(|s| !s.is_empty()) else {
                    continue;
                };
                if !eligible {
                    self.live_hud_items.push(*item);
                    continue;
                }
                let slot_idx = item.slot;
                slot_seen[slot_idx] = true;
                let cached = match &atlas.slots[slot_idx] {
                    HotbarSlotState::Cached { key, .. } if key.matches(stack) => true,
                    HotbarSlotState::Uncacheable { key } if key.matches(stack) => false,
                    _ => {
                        let cell_x = slot_idx as i32 * HOTBAR_CELL_GUI + HOTBAR_CELL_PAD;
                        match models.gather_atlas_gui_item(
                            stack,
                            cell_x,
                            HOTBAR_CELL_PAD,
                            scale.scale as f32,
                            block_atlas,
                            textures,
                        ) {
                            AtlasItemResult::Static(items) => {
                                atlas.slots[slot_idx] = HotbarSlotState::Cached {
                                    key: HotbarSlotKey::from_stack(stack),
                                    items,
                                };
                                atlas.dirty = true;
                                true
                            }
                            AtlasItemResult::Uncacheable => {
                                atlas.slots[slot_idx] = HotbarSlotState::Uncacheable {
                                    key: HotbarSlotKey::from_stack(stack),
                                };
                                false
                            }
                            AtlasItemResult::Pending => {
                                atlas.slots[slot_idx] = HotbarSlotState::Empty;
                                false
                            }
                        }
                    }
                };
                if cached {
                    let u0 = slot_idx as f32 * inv_slots;
                    let u1 = (slot_idx + 1) as f32 * inv_slots;
                    self.hotbar_atlas_quads.push(Quad {
                        rect: [
                            item.x as f32 - pad,
                            item.y as f32 - pad,
                            item.x as f32 + 16.0 + pad,
                            item.y as f32 + 16.0 + pad,
                        ],
                        uv: [u0, 0.0, u1, 1.0],
                        color: 0xFFFF_FFFF,
                        texture: tex_idx,
                        slant: [0.0; 2],
                    });
                } else {
                    self.live_hud_items.push(*item);
                }
            }
            for (i, seen) in slot_seen.iter().enumerate() {
                if !seen && matches!(atlas.slots[i], HotbarSlotState::Cached { .. }) {
                    // Release cached instances for now-empty/hidden hotbar slots.
                    if frame.hud.slots.get(i).is_none_or(Stack::is_empty) {
                        atlas.slots[i] = HotbarSlotState::Empty;
                    }
                }
            }
            if !self.live_hud_items.is_empty() {
                models.gather_gui_items(
                    &self.live_hud_items,
                    &frame.hud.slots,
                    scale.scale as f32,
                    using,
                    block_atlas,
                    textures,
                );
            }
        } else {
            models.gather_gui_items(
                &self.layout.items,
                &frame.hud.slots,
                scale.scale as f32,
                using,
                block_atlas,
                textures,
            );
        }
        // The modules' items with the hotbar's, in the same layer.
        if !self.extras.items().is_empty() {
            models.gather_extra_items(
                self.extras.items(),
                scale.scale as f32,
                block_atlas,
                textures,
            );
        }
        // (Laid out for this frame alone.)
        self.extras.clear();
        self.items = models.take_gui_items();
        if !self.menu.is_empty() {
            Self::gather_menu(
                &self.menu,
                &mut self.menu_drawn,
                models,
                block_atlas,
                textures,
            );
        }
        self.over.clear();
        self.glyphs = models.gui_over(&self.layout, textures, &mut self.over);
        if let Some((view, (mx, my))) = container {
            let background =
                self.container_texture(ruthenium_ui::hud::view_background(view), textures);
            let recipe_book_background = view
                .recipe_book
                .as_ref()
                .and_then(|_| self.container_texture(ruthenium_ui::hud::RECIPE_BOOK, textures));
            let nick = self.memory.nick();
            let s = self.screen.get_or_insert_with(|| {
                let mut s = Screen::default();
                s.memory.nick_set(nick);
                Box::new(s)
            });
            self.map_ready.clear();
            if self.map_pictures {
                let ready = self.map_textures.iter().filter(|m| textures.is_ready(m.1));
                (self.map_ready).extend(ready.map(|(id, t, _)| (*id, t.index())));
            }
            let pictures = GuiBannerPictures { models, textures };
            let draw = ContainerDraw {
                view,
                width: scale.width as i32,
                height: scale.height as i32,
                mouse: (mx.floor() as i32, my.floor() as i32),
                background,
                recipe_book_background,
                partial,
                alt_font: Some(models.alt_font()),
                preview: params.options.container_preview,
                map_pictures: Some(ruthenium_ui::hud::MapPictures {
                    maps: &frame.maps,
                    textures: &self.map_ready,
                    decorations: (self.map_decorations.as_ref()).filter(|_| self.map_pictures),
                }),
                gui_banner_pictures: Some(&pictures),
            };
            let lang = WithKeys {
                lang: models.lang(),
                keys,
            };
            s.layout.container(
                sprites,
                models.font(),
                &lang,
                &mut s.memory,
                &draw,
                &mut s.stacks,
                &mut s.front,
            );
            s.player = match inventory_preview(view, draw.width, draw.height, (mx, my)) {
                Some(preview) => models.gather_gui_player(
                    frame,
                    preview,
                    scale.scale as f32,
                    block_atlas,
                    textures,
                ),
                None => GuiPlayer::default(),
            };
            let (width, height) = (scale.width as i32, scale.height as i32);
            s.gui_book = match gui_book(view, width, height, partial)
                .filter(|_| self.gui_book_shown)
            {
                Some((rect, at)) => models.gather_gui_book(rect, at, scale.scale as f32, textures),
                None => GuiPlayer::default(),
            };
            s.gui_entity = match gui_entity_preview(view, width, height, (mx, my))
                .filter(|_| self.gui_entity_shown)
            {
                Some(GuiEntityPreview::Mount { entity_id, preview }) => models
                    .gather_gui_entity_mount(
                        frame,
                        entity_id,
                        preview,
                        scale.scale as f32,
                        block_atlas,
                        textures,
                    ),
                Some(GuiEntityPreview::Stand { rect, result }) => models.gather_gui_entity_stand(
                    result,
                    rect,
                    scale.scale as f32,
                    block_atlas,
                    textures,
                ),
                None => GuiPlayer::default(),
            };
            let gui_size = (scale.width as i32, scale.height as i32);
            s.gui_banner = match ruthenium_ui::hud::gui_banner_result(view, gui_size.0, gui_size.1)
            {
                Some((rect, stack)) => {
                    models.gather_gui_banner(rect, stack, scale.scale as f32, textures)
                }
                None => GuiBanner::default(),
            };
            models.gather_gui_items(
                &s.layout.items,
                &s.stacks,
                scale.scale as f32,
                None,
                block_atlas,
                textures,
            );
            s.items = models.take_gui_items();
            s.under.clear();
            s.under_glyphs = models.gui_under(&s.layout, &mut s.under);
            s.over.clear();
            s.glyphs = models.gui_over(&s.layout, textures, &mut s.over);
            models.gather_gui_items(
                &s.front.items,
                &s.stacks,
                scale.scale as f32,
                None,
                block_atlas,
                textures,
            );
            s.front_items = models.take_gui_items();
            s.front_over.clear();
            s.front_glyphs = models.gui_over(&s.front, textures, &mut s.front_over);
            s.shown = true;
        }
        // F3 + F4's game mode switcher, where a container screen would be (it opens
        // only over the world).
        if container.is_none()
            && let Some(view) = &self.game_mode_switcher
        {
            let background = self.container_texture(
                ruthenium_ui::hud::GAME_MODE_SWITCHER_BACKGROUND,
                textures,
            );
            let nick = self.memory.nick();
            let s = self.screen.get_or_insert_with(|| {
                let mut s = Screen::default();
                s.memory.nick_set(nick);
                Box::new(s)
            });
            let draw = ruthenium_ui::hud::GameModeSwitcherDraw {
                view,
                width: scale.width as i32,
                height: scale.height as i32,
                background,
            };
            let lang = WithKeys {
                lang: models.lang(),
                keys,
            };
            s.layout.game_mode_switcher(
                sprites,
                models.font(),
                &lang,
                &mut s.memory,
                &draw,
                &mut s.stacks,
            );
            s.front.clear();
            s.player = GuiPlayer::default();
            s.gui_book = GuiPlayer::default();
            s.gui_entity = GuiPlayer::default();
            s.gui_banner = GuiBanner::default();
            models.gather_gui_items(
                &s.layout.items,
                &s.stacks,
                scale.scale as f32,
                None,
                block_atlas,
                textures,
            );
            s.items = models.take_gui_items();
            s.under.clear();
            s.under_glyphs = models.gui_under(&s.layout, &mut s.under);
            s.over.clear();
            s.glyphs = models.gui_over(&s.layout, textures, &mut s.over);
            s.front_items = GuiItems::default();
            s.front_over.clear();
            s.front_glyphs = 0;
            s.shown = true;
        }
        self.dialog_alone = false;
        self.gather_dialog(models, scale.scale as f32, block_atlas, textures);
        let vignette_colour = self.vignette.colour();
        if let Some(texture) = self.vignette_picture.filter(|t| {
            params.vignette && vignette_colour & 0x00FF_FFFF != 0 && textures.is_ready(*t)
        }) {
            let key = (vignette_colour, scale.width, scale.height, texture.index());
            if self.vignette_key != Some(key) {
                build_vignette_quads(
                    &self.vignette_tiles,
                    scale.width as f32,
                    scale.height as f32,
                    vignette_colour,
                    texture.index(),
                    &mut self.vignette_quads,
                );
                self.vignette_key = Some(key);
            }
            self.vignette_active = !self.vignette_quads.is_empty();
        } else {
            self.vignette_active = false;
        }
        self.scale = scale.scale;
    }

    /// Returns `(vignette_texture_index, darkness, hud_px_size)` when the grayscale HUD
    /// vignette is active and eligible to be fused into a fullscreen `WaterOverlay` pass.
    pub(crate) fn vignette_fused(&self) -> Option<(u32, f32, [f32; 2])> {
        if !self.vignette_active || !self.vignette_grayscale || self.vignette_quads.is_empty() {
            return None;
        }
        let (colour, w, h, tex) = self.vignette_key?;
        let darkness = (colour & 0xFF) as f32 / 255.0;
        let s = self.scale as f32;
        Some((tex, darkness, [w as f32 * s, h as f32 * s]))
    }

    /// Draws the frame's HUD into `pass`, which has a depth attachment, on a target of
    /// `size` pixels, or `part` of it. `shared` is the light map and the quads' indices,
    /// which the items are drawn with. `skip_vignette` is set when the preceding
    /// `WaterVignette` pass already folded the grayscale vignette in.
    ///
    /// # Safety
    /// As [`BlockEntityRenderer::draw`]; [`Self::gather`] has run for this frame, and
    /// the frame's uploads have been recorded.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        size: [f32; 2],
        models: &mut BlockEntityRenderer,
        shared: Option<(TextureId, (vk::Buffer, u64))>,
        part: HudPart,
        skip_vignette: bool,
    ) {
        if self.scale == 0 {
            return;
        }
        let scale = self.scale as f32;
        let mut drawn = 0;
        let mut quads = |pass: &mut Pass<'_>,
                         frame_data: &mut FrameData,
                         pipeline: PipelineId,
                         quads: &[Quad]| {
            if quads.is_empty() {
                return;
            }
            let Some((first, bytes)) = frame_data.alloc(quads.len() as u32, gui::QUAD_BYTES) else {
                return;
            };
            gui::write_quads(quads, bytes);
            if pipeline == PipelineId::WorldGui {
                // Split into contiguous flat (untextured/shape) and uniform-texture runs
                // so HUD quads avoid gui.frag's nonuniformEXT waterfall loop and extra
                // varyings while preserving exact draw order.
                let mut i = 0;
                while i < quads.len() {
                    let is_flat = quads[i].texture == NO_TEXTURE || quads[i].is_shape();
                    if is_flat {
                        let start = i;
                        i += 1;
                        while i < quads.len()
                            && (quads[i].texture == NO_TEXTURE || quads[i].is_shape())
                        {
                            i += 1;
                        }
                        let mut push = [0u8; 16];
                        push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                        push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                        push[8..12].copy_from_slice(&scale.to_ne_bytes());
                        push[12..16].copy_from_slice(&(first + start as u32).to_ne_bytes());
                        // SAFETY: as below; every quad in this run is untextured or a shape.
                        unsafe {
                            pass.draw(
                                PipelineId::WorldGuiFlat.index(),
                                &push,
                                6,
                                (i - start) as u32,
                            )
                        };
                    } else {
                        let tex = quads[i].texture;
                        let start = i;
                        i += 1;
                        while i < quads.len() && quads[i].texture == tex && !quads[i].is_shape() {
                            i += 1;
                        }
                        let mut push = [0u8; 20];
                        push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                        push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                        push[8..12].copy_from_slice(&scale.to_ne_bytes());
                        push[12..16].copy_from_slice(&(first + start as u32).to_ne_bytes());
                        push[16..20].copy_from_slice(&tex.to_ne_bytes());
                        // SAFETY: as below; every quad in this run shares `tex` with NearestClamp.
                        unsafe {
                            pass.draw(
                                PipelineId::WorldGuiUniform.index(),
                                &push,
                                6,
                                (i - start) as u32,
                            )
                        };
                    }
                }
            } else {
                let mut push = [0u8; 16];
                push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                push[8..12].copy_from_slice(&scale.to_ne_bytes());
                push[12..16].copy_from_slice(&first.to_ne_bytes());
                // SAFETY: the pipelines are those of passes with a depth attachment, their
                // push constants are laid out as gui.vert declares them, and the quads were
                // just written; their textures (the GUI atlas, the glyphs' pages) have
                // arrived.
                unsafe { pass.draw(pipeline.index(), &push, 6, quads.len() as u32) };
            }
            drawn += quads.len() as u32;
        };
        let mut screen_glyphs = 0;
        if part != HudPart::Screen {
            // Under everything else of the HUD: its picture is smooth, and darkens what is
            // behind it. Only active border strips are drawn so zero interior tiles are skipped.
            if !skip_vignette && self.vignette_active && !self.vignette_quads.is_empty() {
                let count = self.vignette_quads.len() as u32;
                let first_q = self.vignette_quads[0];
                let darkness = (first_q.color & 0xFF) as f32 / 255.0;
                if let Some((first, bytes)) = frame_data.alloc(count, gui::QUAD_BYTES) {
                    gui::write_quads(&self.vignette_quads, bytes);
                    let mut push = [0u8; 24];
                    push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                    push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                    push[8..12].copy_from_slice(&scale.to_ne_bytes());
                    push[12..16].copy_from_slice(&first.to_ne_bytes());
                    push[16..20].copy_from_slice(&first_q.texture.to_ne_bytes());
                    push[20..24].copy_from_slice(&darkness.to_ne_bytes());
                    let pipeline = if self.vignette_grayscale {
                        PipelineId::VignetteGray
                    } else {
                        PipelineId::Vignette
                    };
                    // SAFETY: vignette.vert/frag push constants match and the texture has arrived.
                    unsafe { pass.draw(pipeline.index(), &push, 6, count) };
                }
            }
            // The camera overlays over the vignette and under the crosshair
            // (`Hud.extractCameraOverlays`), each sampled as its picture says.
            for (quad, sampler, pipeline) in &self.camera_overlays.drawn {
                let Some((first, bytes)) = frame_data.alloc(1, gui::QUAD_BYTES) else {
                    break;
                };
                gui::write_quad_with(*quad, *sampler, bytes);
                let mut push = [0u8; 16];
                push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                push[8..12].copy_from_slice(&scale.to_ne_bytes());
                push[12..16].copy_from_slice(&first.to_ne_bytes());
                // SAFETY: as the quads below; its picture has arrived (or it has none).
                unsafe { pass.draw(pipeline.index(), &push, 6, 1) };
            }
            quads(
                pass,
                frame_data,
                PipelineId::Crosshair,
                self.layout.crosshair.quads(),
            );
            // The space look's slabs, under the rest of the HUD.
            // SAFETY: as the quads'; they sample no texture (they are flat).
            unsafe {
                crate::draw_shapes(
                    pass,
                    frame_data,
                    size,
                    &self.space.shapes,
                    None,
                    [1.0; 2],
                    PipelineId::WorldShape.index(),
                );
            }
            quads(
                pass,
                frame_data,
                PipelineId::WorldGui,
                self.layout.under.quads(),
            );
            if !self.hotbar_atlas_quads.is_empty()
                && self
                    .hotbar_atlas
                    .as_ref()
                    .is_some_and(|a| a.baked && !a.dirty)
            {
                quads(
                    pass,
                    frame_data,
                    PipelineId::WorldGui,
                    &self.hotbar_atlas_quads,
                );
            }
            if let Some((lightmap, indices)) =
                shared.filter(|_| !self.items.is_empty())
            {
                // Among themselves the items' faces hide each other; drawing in the
                // [0.75, 0.875] depth slice puts them in front of both the world and
                // the hand without a full-screen mid-pass depth clear.
                pass.set_depth_range(0.75, 0.875);
                models.put_gui_items(std::mem::take(&mut self.items));
                // SAFETY: the caller's.
                unsafe { models.draw_gui_items(pass, frame_data, size, lightmap, indices) };
            }
            quads(pass, frame_data, PipelineId::WorldGui, &self.over);
            // The space look's words over all of the HUD, and its top layer over them.
            // SAFETY: as the quads'; their atlas has arrived (see `gather`), the slabs
            // sample no texture.
            unsafe {
                let atlas = self.space.atlas.map_or(0, TextureId::index);
                let text = PipelineId::WorldText.index();
                crate::draw_glyphs(pass, frame_data, size, &self.space.glyphs, atlas, text);
                if !self.space.top_shapes.is_empty() || !self.space.top_glyphs.is_empty() {
                    crate::draw_shapes(
                        pass,
                        frame_data,
                        size,
                        &self.space.top_shapes,
                        None,
                        [1.0; 2],
                        PipelineId::WorldShape.index(),
                    );
                    crate::draw_glyphs(pass, frame_data, size, &self.space.top_glyphs, atlas, text);
                }
            }
            // A container screen over all of the HUD, its items over its own quads.
            if let Some(s) = self.screen.as_mut().filter(|s| s.shown) {
                quads(pass, frame_data, PipelineId::WorldGui, &s.under);
                if let Some((lightmap, indices)) = shared.filter(|_| !s.player.is_empty()) {
                    // SAFETY: the caller's.
                    unsafe {
                        models.draw_gui_player(
                            pass,
                            frame_data,
                            size,
                            lightmap,
                            indices,
                            &mut s.player,
                        )
                    };
                }
                if let Some((lightmap, indices)) = shared.filter(|_| !s.gui_book.is_empty()) {
                    // SAFETY: the caller's.
                    unsafe {
                        models.draw_gui_player(
                            pass,
                            frame_data,
                            size,
                            lightmap,
                            indices,
                            &mut s.gui_book,
                        )
                    };
                }
                if let Some((lightmap, indices)) = shared.filter(|_| !s.gui_entity.is_empty()) {
                    // SAFETY: the caller's.
                    unsafe {
                        models.draw_gui_player(
                            pass,
                            frame_data,
                            size,
                            lightmap,
                            indices,
                            &mut s.gui_entity,
                        )
                    };
                }
                // A loom's banner, over the window like the player (`GuiBannerResultRenderer`).
                if let Some((lightmap, indices)) = shared.filter(|_| !s.gui_banner.is_empty()) {
                    // SAFETY: the caller's.
                    unsafe {
                        let banner = &mut s.gui_banner;
                        models.draw_gui_banner(pass, frame_data, size, lightmap, indices, banner)
                    };
                }
                if let Some((lightmap, indices)) = shared.filter(|_| !s.layout.items.is_empty()) {
                    pass.set_depth_range(0.875, 0.9375);
                    models.put_gui_items(std::mem::take(&mut s.items));
                    // SAFETY: the caller's.
                    unsafe { models.draw_gui_items(pass, frame_data, size, lightmap, indices) };
                }
                quads(pass, frame_data, PipelineId::WorldGui, &s.over);
                // The cursor's stratum: its stack over the window's items and their counts,
                // and its own count and the tooltips over that.
                quads(
                    pass,
                    frame_data,
                    PipelineId::WorldGui,
                    s.front.under.quads(),
                );
                if let Some((lightmap, indices)) = shared.filter(|_| !s.front.items.is_empty()) {
                    pass.set_depth_range(0.9375, 0.96875);
                    models.put_gui_items(std::mem::take(&mut s.front_items));
                    // SAFETY: the caller's.
                    unsafe { models.draw_gui_items(pass, frame_data, size, lightmap, indices) };
                }
                quads(pass, frame_data, PipelineId::WorldGui, &s.front_over);
                screen_glyphs = s.under_glyphs + s.glyphs + s.front_glyphs;
            }
        }
        if part != HudPart::UnderScreen {
            // A dialog's screen over all of that, layer by layer.
            let mut dialog_items_drawn = false;
            for piece in &mut self.dialog_drawn {
                quads(pass, frame_data, PipelineId::WorldGui, &piece.under);
                if piece.has_items
                    && let Some((lightmap, indices)) = shared
                {
                    if dialog_items_drawn {
                        pass.clear_depth();
                    } else {
                        pass.set_depth_range(0.96875, 1.0);
                        dialog_items_drawn = true;
                    }
                    models.put_gui_items(std::mem::take(&mut piece.items));
                    // SAFETY: the caller's.
                    unsafe { models.draw_gui_items(pass, frame_data, size, lightmap, indices) };
                }
                quads(pass, frame_data, PipelineId::WorldGui, &piece.over);
                screen_glyphs += piece.glyphs;
            }
        }
        let hud_glyphs = if part == HudPart::Screen {
            0
        } else {
            self.glyphs
        };
        let stats = HudStats {
            quads: drawn.saturating_sub(hud_glyphs + screen_glyphs),
            items: self.layout.items.len() as u32,
            glyphs: hud_glyphs + screen_glyphs,
        };
        // (The screen drawn apart adds to what was drawn under it.)
        if part == HudPart::Screen {
            self.stats.quads += stats.quads;
            self.stats.glyphs += stats.glyphs;
        } else {
            self.stats = stats;
        }
    }
}
