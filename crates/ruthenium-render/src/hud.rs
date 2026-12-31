//! The HUD over the world: `ruthenium-ui` lays it out from what a frame of the game
//! thread says of the player, and it is drawn here in vanilla's order: the crosshair, the
//! quads under the hotbar's items, the items (models, seen straight on with the lights of
//! a GUI), and the quads over them with the texts between them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ruthenium_assets::atlas::Atlas;
use ruthenium_gpu::{
    Arrival, DepthTarget, Encoder, FrameData, Gpu, Pass, Pipelines, TextureDesc, TextureId,
    TextureTable, UploadRing, vk,
};
use ruthenium_protocol::item::ComponentPatch;
use ruthenium_protocol::text::{BoundKeys, WithKeys};
use ruthenium_sim::hud::OFF_HAND;
use ruthenium_sim::hud_text::{CHAT_FADE, ListScores};
use ruthenium_sim::item::Stack;
use ruthenium_sim::scene::{Frame, Terrain};
use ruthenium_sim::session::ContainerView;
use ruthenium_ui::hud::debug_screen::{DebugCharts, DebugScreenView, debug_scale};
use ruthenium_ui::hud::dialog::DialogLayers;
use ruthenium_ui::hud::{
    ChatInput, ChatShown, ContainerDraw, HudExtras, HudHealth, HudItem, HudLayout, HudMemory,
    HudOptions, HudParts, HudSprites, HudText, HudView,
};
use ruthenium_ui::{GuiScale, NO_TEXTURE, Quad, Sprites};

use crate::DialogKind;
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

/// Screens' pictures kept however long ago they were shown.
const CONTAINERS_KEPT: usize = 4;
/// How long the space look's target is kept without a module that needs it.
const SPACE_CACHE_KEPT: Duration = Duration::from_secs(10);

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

impl Default for EyeLight {
    fn default() -> Self {
        Self {
            level: 15,
            ambient: 0.0,
        }
    }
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
/// horizontally and identical row run patterns vertically. Interior strip boundaries are
/// snapped conservatively to even physical pixels (2×2 pixel-quad aligned) with exact
/// linear UVs (`px / px_size`) so adjacent strips share clean quad boundaries without
/// wasted helper invocations.
fn build_vignette_quads(
    tiles: &[u8; VIGNETTE_GRID * VIGNETTE_GRID],
    width: f32,
    height: f32,
    scale: u32,
    colour: u32,
    texture: u32,
    out: &mut Vec<Quad>,
) {
    out.clear();
    let darkness = colour & 0xFF;
    if darkness == 0 || width <= 0.0 || height <= 0.0 {
        return;
    }
    let scale_f = scale.max(1) as f32;
    let px_w = width * scale_f;
    let px_h = height * scale_f;
    let inv = 1.0 / VIGNETTE_GRID as f32;
    let snap_2px = px_w >= (VIGNETTE_GRID as f32) * 4.0 && px_h >= (VIGNETTE_GRID as f32) * 4.0;
    let floor_even = |v: f32| ((v.floor().max(0.0) as u32) & !1) as f32;
    let ceil_even = |v: f32, max_v: f32| {
        (((v.ceil().max(0.0) as u32).saturating_add(1)) & !1).min(max_v as u32) as f32
    };
    let round_even =
        |v: f32, max_v: f32| (((v * 0.5).round().max(0.0) as u32) * 2).min(max_v as u32) as f32;
    let is_active = |gx: usize, gy: usize| {
        u32::from(tiles[gy * VIGNETTE_GRID + gx]) * darkness > VIGNETTE_DISCARD_PRODUCT
    };
    let mut y_px = [0.0f32; VIGNETTE_GRID + 1];
    y_px[0] = 0.0;
    y_px[VIGNETTE_GRID] = px_h;
    for (gy, slot) in y_px.iter_mut().enumerate().take(VIGNETTE_GRID).skip(1) {
        let exact = gy as f32 * px_h * inv;
        if !snap_2px {
            *slot = exact;
            continue;
        }
        let mut opens_down = false;
        let mut closes_down = false;
        for gx in 0..VIGNETTE_GRID {
            let above = is_active(gx, gy - 1);
            let below = is_active(gx, gy);
            if !above && below {
                opens_down = true;
            } else if above && !below {
                closes_down = true;
            }
        }
        *slot = match (opens_down, closes_down) {
            (true, false) => floor_even(exact),
            (false, true) => ceil_even(exact, px_h),
            (false, false) => round_even(exact, px_h),
            (true, true) => exact,
        };
    }
    let inv_scale = 1.0 / scale_f;
    let inv_px_w = 1.0 / px_w;
    let inv_px_h = 1.0 / px_h;
    let quad_px = |px0: f32, py0: f32, px1: f32, py1: f32| Quad {
        rect: [
            px0 * inv_scale,
            py0 * inv_scale,
            px1 * inv_scale,
            py1 * inv_scale,
        ],
        uv: [
            px0 * inv_px_w,
            py0 * inv_px_h,
            px1 * inv_px_w,
            py1 * inv_px_h,
        ],
        color: colour,
        texture,
        slant: [0.0; 2],
    };
    let snap_x_run = |x0: usize, x1: usize| -> (f32, f32) {
        let px0 = if x0 == 0 {
            0.0
        } else if snap_2px {
            floor_even(x0 as f32 * px_w * inv)
        } else {
            x0 as f32 * px_w * inv
        };
        let px1 = if x1 == VIGNETTE_GRID {
            px_w
        } else if snap_2px {
            ceil_even(x1 as f32 * px_w * inv, px_w)
        } else {
            x1 as f32 * px_w * inv
        };
        (px0, px1)
    };
    let mut prev_runs: Vec<(f32, f32)> = Vec::new();
    let mut cur_runs: Vec<(f32, f32)> = Vec::new();
    let mut band_y0 = 0usize;
    for gy in 0..VIGNETTE_GRID {
        cur_runs.clear();
        let mut gx = 0;
        while gx < VIGNETTE_GRID {
            if !is_active(gx, gy) {
                gx += 1;
                continue;
            }
            let start = gx;
            gx += 1;
            while gx < VIGNETTE_GRID && is_active(gx, gy) {
                gx += 1;
            }
            let (px0, px1) = snap_x_run(start, gx);
            if let Some(last) = cur_runs.last_mut()
                && px0 <= last.1
            {
                last.1 = last.1.max(px1);
            } else {
                cur_runs.push((px0, px1));
            }
        }
        if gy > 0 && cur_runs != prev_runs {
            let py0 = y_px[band_y0];
            let py1 = y_px[gy];
            for &(px0, px1) in &prev_runs {
                out.push(quad_px(px0, py0, px1, py1));
            }
            band_y0 = gy;
            std::mem::swap(&mut prev_runs, &mut cur_runs);
        } else if gy == 0 {
            std::mem::swap(&mut prev_runs, &mut cur_runs);
        }
    }
    let py0 = y_px[band_y0];
    let py1 = y_px[VIGNETTE_GRID];
    for &(px0, px1) in &prev_runs {
        out.push(quad_px(px0, py0, px1, py1));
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
    /// Whether [`Self::update`] will actually consume `light` for `(epoch, ticks)`:
    /// `elapsed > 0` only when a new tick of the same level has arrived.
    fn needs_light(&self, epoch: u64, ticks: u64) -> bool {
        self.at
            .is_some_and(|(level, last)| level == epoch && ticks > last)
    }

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

/// Why a frame's HUD had to be laid out again, or could not be kept for the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaidOut {
    ChatOpen,
    Container,
    ModuleParts,
    Menu,
    GameModes,
    Spectator,
    ItemPop,
    Cooldown,
    ActionBar,
    Title,
    Saturation,
    HitMarker,
    Hearts,
    /// Something on it changed.
    Changed,
    /// Something on it changes every tick.
    EveryTick,
    /// It was laid out, but not all of it had arrived.
    ItemsPending,
    Faces,
    Glyphs,
}

impl LaidOut {
    const NAMES: [&str; 18] = [
        "chat open",
        "container screen",
        "modules' parts",
        "menu items",
        "game mode switcher",
        "spectator",
        "item just picked up",
        "cooldown",
        "action bar fading",
        "title fading",
        "saturation flashing",
        "hit marker",
        "hearts settling",
        "changed",
        "changing every tick",
        "items not ready",
        "player list faces",
        "glyphs not ready or obfuscated",
    ];
}

/// How often the HUD was laid out, and why.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HudCacheStats {
    /// Frames with a HUD, and those of them that drew the last one's again.
    pub frames: u64,
    pub kept: u64,
    /// Frames by [`LaidOut`]; one may count under several.
    reasons: [u64; LaidOut::NAMES.len()],
}

impl HudCacheStats {
    fn note(&mut self, why: LaidOut) {
        self.reasons[why as usize] += 1;
    }

    /// The reasons there were, the commonest first.
    pub fn reasons(&self) -> Vec<(&'static str, u64)> {
        let mut out: Vec<_> = (LaidOut::NAMES.into_iter().zip(self.reasons))
            .filter(|r| r.1 > 0)
            .collect();
        out.sort_by_key(|r| std::cmp::Reverse(r.1));
        out
    }
}

/// What of `frame`'s HUD looks different from one frame to the next within a tick, so
/// that it cannot be kept (`Hud::gather` adds what only the renderer knows).
fn moving_parts(
    frame: &Frame,
    partial: f32,
    params: &HudParams,
    health: &HudHealth,
    mut why: impl FnMut(LaidOut),
) {
    let (h, texts) = (&frame.hud, &frame.hud.texts);
    let mut note = |on: bool, reason| {
        if on {
            why(reason);
        }
    };
    note(h.spectator, LaidOut::Spectator);
    note(h.pop.iter().any(|&p| p != 0), LaidOut::ItemPop);
    note(
        h.cooldowns.iter().any(|c| c.of != 0.0 || c.left != 0.0),
        LaidOut::Cooldown,
    );
    note(
        (texts.overlay.as_ref()).is_some_and(|o| !ruthenium_ui::hud::overlay_holds(o, partial)),
        LaidOut::ActionBar,
    );
    note(
        (texts.title.as_ref()).is_some_and(|t| !ruthenium_ui::hud::title_holds(t)),
        LaidOut::Title,
    );
    note(
        h.survival
            && (params.options.saturation)
                .is_some_and(|s| ruthenium_ui::hud::saturation_flashes(s, h)),
        LaidOut::Saturation,
    );
    note(
        (params.options.hit_marker.as_ref())
            .is_some_and(|s| ruthenium_ui::hud::hit_marker_shows(s, h, partial)),
        LaidOut::HitMarker,
    );
    note(h.survival && !health.is_settled(h.health), LaidOut::Hearts);
}

/// The slot of the item being used, which shows the use too (the selected one, or the other
/// hand's), for how many ticks it has been used and how many it has left.
fn used_item(frame: &Frame) -> Option<(usize, i32, i32)> {
    let r = &frame.player.first_person;
    r.using.map(|off_hand| {
        let slot = if off_hand {
            OFF_HAND
        } else {
            usize::try_from(frame.hud.selected).unwrap_or(0)
        };
        let ticks = r.use_duration[usize::from(off_hand)] - r.use_remaining;
        (slot, ticks, r.use_remaining)
    })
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
        // (The menus may destroy the texture once nothing is laid out from it.)
        self.atlas = None;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SpaceCacheDirty {
    #[default]
    Clean,
    Partial,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SpaceCluster {
    rect: [i32; 4],
    hash: u64,
    dirty: bool,
}

/// Persistent off-screen texture caching the Space Style HUD modules (non-overlapping slabs
/// with rims and all MSDF glyphs with shadows) partitioned into disjoint pixel clusters. Steady
/// frames composite only the occupied cluster rectangles in a single `WorldGuiUniformPremul`
/// draw call; moving/updating modules (e.g. coordinates or FPS) incrementally clear and
/// re-render only their own scissored cluster.
#[derive(Debug)]
struct SpaceLayerCache {
    target: TextureId,
    format: vk::Format,
    width: u32,
    height: u32,
    clusters: Vec<SpaceCluster>,
    cached_shapes: Vec<ruthenium_ui::modern::Shape>,
    cached_glyphs: Vec<ruthenium_ui::text::GlyphQuad>,
    shape_clusters: Vec<usize>,
    glyph_clusters: Vec<usize>,
    atlas_index: u32,
    /// Pre-serialized `gui::write_quads` pixel-space quads (one per cluster, `scale = 1.0`).
    blit_quads: Vec<Quad>,
    blit_bytes: Vec<u8>,
    /// Reusable scratch buffers for partial scissored bakes and overlap tests.
    scratch_shapes: Vec<ruthenium_ui::modern::Shape>,
    scratch_glyphs: Vec<ruthenium_ui::text::GlyphQuad>,
    scratch_rects: Vec<[i32; 4]>,
    scratch_hashes: Vec<u64>,
    dirty: SpaceCacheDirty,
    baked: bool,
}

impl SpaceLayerCache {
    /// A cache in `target`, of `size` pixels, nothing baked into it yet.
    fn new(target: TextureId, format: vk::Format, size: [u32; 2]) -> SpaceLayerCache {
        SpaceLayerCache {
            target,
            format,
            width: size[0],
            height: size[1],
            clusters: Vec::new(),
            cached_shapes: Vec::new(),
            cached_glyphs: Vec::new(),
            shape_clusters: Vec::new(),
            glyph_clusters: Vec::new(),
            atlas_index: 0,
            blit_quads: Vec::new(),
            blit_bytes: Vec::new(),
            scratch_shapes: Vec::new(),
            scratch_glyphs: Vec::new(),
            scratch_rects: Vec::new(),
            scratch_hashes: Vec::new(),
            dirty: SpaceCacheDirty::Clean,
            baked: false,
        }
    }
}

/// Rounds a float pixel rect `[x0, y0, x1, y1]` outward by 1 px for anti-aliased edge
/// safety and clamps to `[0..w, 0..h]`. Returns `None` if empty.
fn pad_clamp_rect(rect: [f32; 4], w: i32, h: i32) -> Option<[i32; 4]> {
    let x0 = (rect[0].floor() as i32 - 1).clamp(0, w);
    let y0 = (rect[1].floor() as i32 - 1).clamp(0, h);
    let x1 = (rect[2].ceil() as i32 + 1).clamp(x0, w);
    let y1 = (rect[3].ceil() as i32 + 1).clamp(y0, h);
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
}

/// Merges overlapping integer pixel rects in-place until all remaining rects are pairwise
/// disjoint, sorted deterministically by `(y0, x0)`.
fn merge_disjoint_rects(rects: &mut Vec<[i32; 4]>) {
    let mut changed = true;
    while changed {
        changed = false;
        let mut i = 0;
        while i < rects.len() {
            let mut j = i + 1;
            while j < rects.len() {
                let a = rects[i];
                let b = rects[j];
                if a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1] {
                    rects[i] = [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ];
                    rects.swap_remove(j);
                    changed = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
    }
    rects.sort_unstable_by_key(|r| (r[1], r[0], r[3], r[2]));
}

/// FNV-1a by whole words (a byte at a time takes more than twice as long), with the high
/// bits folded back in, which the multiplication only ever moves up.
fn fnv1a_u32(h: u64, v: u32) -> u64 {
    let h = (h ^ u64::from(v)).wrapping_mul(0x0000_0100_0000_01b3);
    h ^ (h >> 32)
}

fn hash_shape(mut h: u64, s: &ruthenium_ui::modern::Shape) -> u64 {
    h = fnv1a_u32(h, 0x5348_4150);
    for v in s.rect {
        h = fnv1a_u32(h, v.to_bits());
    }
    for v in s.fill {
        h = fnv1a_u32(h, v.to_bits());
    }
    h = fnv1a_u32(h, s.radius.to_bits());
    h = fnv1a_u32(h, s.ring.to_bits());
    h = fnv1a_u32(h, u32::from(s.glass));
    h = fnv1a_u32(h, s.highlight.to_bits());
    h = fnv1a_u32(h, s.refraction.to_bits());
    h = fnv1a_u32(h, s.bevel.to_bits());
    for v in s.clip.rect {
        h = fnv1a_u32(h, v.to_bits());
    }
    h = fnv1a_u32(h, s.clip.opacity.to_bits());
    h
}

fn hash_glyph(mut h: u64, g: &ruthenium_ui::text::GlyphQuad) -> u64 {
    h = fnv1a_u32(h, 0x474C_5950);
    for v in g.rect {
        h = fnv1a_u32(h, v.to_bits());
    }
    for v in g.uv {
        h = fnv1a_u32(h, v.to_bits());
    }
    for v in g.color {
        h = fnv1a_u32(h, v.to_bits());
    }
    h = fnv1a_u32(h, g.range.to_bits());
    for v in g.clip.rect {
        h = fnv1a_u32(h, v.to_bits());
    }
    h = fnv1a_u32(h, g.clip.opacity.to_bits());
    h
}

fn rects_overlap_f32(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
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
    /// The stack picked in a bundle, which shows open with it and is not of the patch.
    picked: i32,
}

impl HotbarSlotKey {
    fn from_stack(stack: &Stack) -> Self {
        Self {
            item: stack.item,
            patch: stack.patch.clone(),
            picked: stack.bundle_selected(),
        }
    }

    fn matches(&self, stack: &Stack) -> bool {
        self.item == stack.item
            && self.picked == stack.bundle_selected()
            && (Arc::ptr_eq(&self.patch, &stack.patch) || self.patch == stack.patch)
    }
}

/// Cache state for one hotbar slot inside [`HotbarAtlas`].
#[derive(Debug, Default)]
enum HotbarSlotState {
    #[default]
    Empty,
    /// Static opaque/cutout item rendered into the atlas (or queued to bake this frame).
    Cached { key: HotbarSlotKey, items: GuiItems },
    /// Dynamic, translucent, glinting, or animated item drawn live while unchanged.
    Uncacheable { key: HotbarSlotKey },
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
    pictures_rev: u64,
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

/// Pre-split contiguous draw run inside [`PackedQuads`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PackedQuadRun {
    /// `None`: untextured/shape (`WorldGuiFlat` / `WorldGuiFlatOpaque`);
    /// `Some(tex)`: uniform texture (`WorldGuiUniform` / `WorldGuiUniformOpaque`).
    texture: Option<u32>,
    /// True when `Blend::Opaque` is pixel-identical to `Blend::Alpha` for every quad in the run.
    opaque: bool,
    start: u32,
    count: u32,
}

#[inline]
fn flat_quad_opaque(q: &Quad) -> bool {
    (q.color >> 24) == 0xFF && (!q.is_shape() || q.shape_alpha() == 0xFFFF_FFFF)
}

/// Conservative screen-space AABB `[min_x, min_y, max_x, max_y]` of a GUI quad (accounting
/// for arbitrary shape corners and italic `slant`).
#[inline]
fn quad_aabb(q: &Quad) -> [f32; 4] {
    if q.is_shape() {
        let c = q.corners();
        let mut min_x = c[0][0];
        let mut max_x = c[0][0];
        let mut min_y = c[0][1];
        let mut max_y = c[0][1];
        for p in &c[1..] {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        return [min_x, min_y, max_x, max_y];
    }
    let [x0, y0, x1, y1] = q.rect;
    let s_lo = q.slant[0].min(q.slant[1]).min(0.0);
    let s_hi = q.slant[0].max(q.slant[1]).max(0.0);
    [x0.min(x1) + s_lo, y0.min(y1), x0.max(x1) + s_hi, y0.max(y1)]
}

#[inline]
fn aabb_overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

#[inline]
fn aabb_union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// Merges two consecutive, axis-aligned, non-shape, identical-colour flat quads sharing an
/// exact horizontal or vertical edge (e.g. stacked chat backgrounds or tag bars), preserving
/// exact Vulkan top-left rasterization while eliminating interior 2×2 seam helper lanes.
#[inline]
fn try_merge_flat(prev: &mut Quad, next: &Quad) -> bool {
    if prev.is_shape()
        || next.is_shape()
        || prev.texture != NO_TEXTURE
        || next.texture != NO_TEXTURE
        || prev.color != next.color
        || prev.slant != [0.0; 2]
        || next.slant != [0.0; 2]
    {
        return false;
    }
    if prev.rect[0] == next.rect[0]
        && prev.rect[2] == next.rect[2]
        && prev.rect[1] <= prev.rect[3]
        && next.rect[1] <= next.rect[3]
    {
        if prev.rect[3] == next.rect[1] {
            prev.rect[3] = next.rect[3];
            return true;
        }
        if next.rect[3] == prev.rect[1] {
            prev.rect[1] = next.rect[1];
            return true;
        }
    }
    if prev.rect[1] == next.rect[1]
        && prev.rect[3] == next.rect[3]
        && prev.rect[0] <= prev.rect[2]
        && next.rect[0] <= next.rect[2]
    {
        if prev.rect[2] == next.rect[0] {
            prev.rect[2] = next.rect[2];
            return true;
        }
        if next.rect[2] == prev.rect[0] {
            prev.rect[0] = next.rect[0];
            return true;
        }
    }
    false
}

/// How many consecutive quads of a [`QuadBucket`] share a box.
const QUAD_BLOCK: usize = 16;

/// Quads of one `(texture, opaque)` pipeline key, drawn together in the order they are in.
struct QuadBucket {
    texture: Option<u32>,
    opaque: bool,
    bounds: [f32; 4],
    quads: Vec<Quad>,
    aabbs: Vec<[f32; 4]>,
    /// The box round every [`QUAD_BLOCK`] of `aabbs`: a face or an icon between two names
    /// would otherwise be held against every glyph of the names before it.
    blocks: Vec<[f32; 4]>,
}

impl QuadBucket {
    fn overlaps(&self, aabb: [f32; 4]) -> bool {
        aabb_overlaps(self.bounds, aabb)
            && (self.blocks.iter().zip(self.aabbs.chunks(QUAD_BLOCK))).any(|(&block, aabbs)| {
                aabb_overlaps(block, aabb) && aabbs.iter().any(|&qa| aabb_overlaps(qa, aabb))
            })
    }

    fn push(&mut self, q: &Quad, aabb: [f32; 4]) {
        let merged = self.texture.is_none()
            && (self.quads.last_mut()).is_some_and(|prev| try_merge_flat(prev, q));
        if !merged {
            if self.quads.len().is_multiple_of(QUAD_BLOCK) {
                self.blocks.push(aabb);
            }
            self.quads.push(*q);
            self.aabbs.push(aabb);
        }
        // (A merged quad has grown, and its boxes with it.)
        self.bounds = aabb_union(self.bounds, aabb);
        let last = [self.blocks.last_mut(), self.aabbs.last_mut()];
        for grown in last.into_iter().flatten() {
            *grown = aabb_union(*grown, aabb);
        }
    }
}

/// Pre-serialized `gui::write_quads` byte stream and pre-split `WorldGuiFlat`/`WorldGuiUniform`
/// (and their `Opaque` fast-path variants) runs for HUD quad lists, built once per tick / layout
/// change and copied directly in `draw`.
#[derive(Debug, Default)]
struct PackedQuads {
    bytes: Vec<u8>,
    runs: Vec<PackedQuadRun>,
    count: u32,
}

impl PackedQuads {
    /// Packs quads with every texture taken to have see-through parts.
    fn pack_plain(&mut self, quads: &[Quad]) {
        self.pack_inner(quads, true, |_, _| false);
    }

    fn pack(&mut self, quads: &[Quad], is_binary_alpha_tex: impl Fn(u32, [f32; 4]) -> bool) {
        self.pack_inner(quads, true, is_binary_alpha_tex);
    }

    /// Packs quads without splitting opaque vs translucent pipelines (for `Blend::Invert`
    /// crosshair draws where all textured quads use `CrosshairUniform`).
    fn pack_uniform_blend(&mut self, quads: &[Quad]) {
        self.pack_inner(quads, false, |_, _| false);
    }

    fn pack_inner(
        &mut self,
        quads: &[Quad],
        split_opaque: bool,
        is_binary_alpha_tex: impl Fn(u32, [f32; 4]) -> bool,
    ) {
        self.runs.clear();
        self.count = 0;
        if quads.is_empty() {
            self.bytes.clear();
            return;
        }
        // Dependency-preserving run coalescing: groups quads sharing the same
        // `(texture, opaque)` pipeline key while strictly preserving relative draw order for
        // every pair of quads whose screen-space AABBs overlap. Also drops invisible alpha=0
        // flat fills and merges contiguous identical-colour flat fills (e.g. chat backgrounds).
        let mut buckets: Vec<QuadBucket> = Vec::new();
        for q in quads {
            let is_flat = q.texture == NO_TEXTURE || q.is_shape();
            if is_flat && !q.is_shape() && (q.color >> 24) == 0 {
                continue;
            }
            let (texture, opaque) = if is_flat {
                (None, split_opaque && flat_quad_opaque(q))
            } else {
                let opaque =
                    split_opaque && (q.color >> 24) == 0xFF && is_binary_alpha_tex(q.texture, q.uv);
                (Some(q.texture), opaque)
            };
            let aabb = quad_aabb(q);
            // The quads of one draw are blended in their order, so a bucket of its own key
            // takes a quad whatever it overlaps there. Asking that first keeps long text
            // linear: a glyph is not held against the ones before it.
            let same_key = |b: &QuadBucket| b.texture == texture && b.opaque == opaque;
            let last = buckets
                .iter()
                .rposition(|b| same_key(b) || b.overlaps(aabb));
            match last {
                Some(i) if same_key(&buckets[i]) => buckets[i].push(q, aabb),
                _ => {
                    let mut bucket = QuadBucket {
                        texture,
                        opaque,
                        bounds: aabb,
                        quads: Vec::new(),
                        aabbs: Vec::new(),
                        blocks: Vec::new(),
                    };
                    bucket.push(q, aabb);
                    buckets.insert(last.map_or(0, |i| i + 1), bucket);
                }
            }
        }
        let total_quads: usize = buckets.iter().map(|b| b.quads.len()).sum();
        self.count = total_quads as u32;
        self.bytes.resize(total_quads * gui::QUAD_BYTES as usize, 0);
        if total_quads == 0 {
            return;
        }
        let stride = gui::QUAD_BYTES as usize;
        let mut cursor = 0usize;
        for b in buckets {
            if b.quads.is_empty() {
                continue;
            }
            let len = b.quads.len();
            gui::write_quads(
                &b.quads,
                &mut self.bytes[cursor * stride..(cursor + len) * stride],
            );
            self.runs.push(PackedQuadRun {
                texture: b.texture,
                opaque: b.opaque,
                start: cursor as u32,
                count: len as u32,
            });
            cursor += len;
        }
    }
}

/// What a kept HUD shows of the frame it was laid out for: it is drawn again only while all
/// of this is the same (and only without [`moving_parts`]).
#[derive(Debug, Clone, PartialEq)]
struct FrameKey {
    epoch: u64,
    hud_revision: u64,
    /// `Some(frame.ticks)` only when a tick-driven HUD animation (heart blink/shake, food
    /// shake, air wobble, effect pulse, selected-item highlight, visible chat fade, or the
    /// tab list's hearts) is active; `None` lets the cache stay hot across quiet ticks too.
    ticks: Option<u64>,
    /// The slot of the item being used, which is gathered in every frame and not baked.
    using: Option<usize>,
    /// How much of each boss bar is full: that moves between two ticks.
    bosses: Vec<i32>,
}

impl FrameKey {
    fn of(frame: &Frame, health: &HudHealth, now: Instant) -> FrameKey {
        let (h, texts) = (&frame.hud, &frame.hud.texts);
        let tick_dependent = (h.survival
            && (health.is_blinking(h.ticks)
                || h.health.ceil() as i32 + h.absorption.ceil() as i32 <= 4
                || h.effects.iter().any(|e| e.animates(true))
                || h.saturation <= 0.0
                || h.eye_in_water
                || h.air < h.max_air))
            || texts.selected.is_some()
            || (texts.players.as_ref()).is_some_and(|l| l.scores == ListScores::Hearts)
            || (texts.chat.iter().take(20))
                .any(|m| CHAT_FADE.contains(&h.ticks.wrapping_sub(m.added)));
        FrameKey {
            epoch: frame.epoch,
            hud_revision: frame.hud_revision,
            ticks: tick_dependent.then_some(frame.ticks),
            using: used_item(frame).map(|u| u.0),
            bosses: (texts.bosses.iter())
                .map(|b| ruthenium_ui::hud::boss_width(b, now))
                .collect(),
        }
    }
}

/// Identity key for reusing [`HudLayout`], `over` quads, `hotbar_atlas_quads`, and
/// pre-packed quad buffers across sub-tick frames (including camera turns) when no
/// sub-tick HUD animation is active.
#[derive(Debug, Clone, PartialEq)]
struct HudCacheKey {
    frame: FrameKey,
    size: [u32; 2],
    gui_scale: u32,
    force_unicode: bool,
    options: HudOptions,
    parts: HudParts,
    effects_hide_vanilla: bool,
    keys_ptr: usize,
    lang_ptr: usize,
    nick_rev: u64,
    skins_rev: u64,
    pictures_rev: u64,
    lightmap_max: u32,
    glint_visible: bool,
    block_atlas_ready: bool,
    hotbar_atlas_tex: Option<u32>,
}

/// Returns `true` iff every non-`under` HUD text line has no `§k` obfuscated glyphs and
/// every visible glyph quad was emitted (i.e. all referenced glyph font pages were ready).
fn all_hud_glyphs_cacheable(
    layout: &HudLayout,
    font: &ruthenium_assets::Font,
    alt_font: &ruthenium_assets::Font,
    emitted_glyphs: u32,
) -> bool {
    // Matches `block_entity::renderer::SEEN`.
    const SEEN: u32 = 26;
    let mut expected = 0u32;
    for t in layout.texts() {
        if t.under {
            continue;
        }
        let f = if t.alt { alt_font } else { font };
        let mut count_char = |c: char, style: ruthenium_protocol::text::Style| -> bool {
            if style.obfuscated {
                return false;
            }
            let color = style
                .color
                .map_or(t.color, |rgb| t.color & 0xFF00_0000 | rgb);
            let shadow_alpha = match style.shadow {
                Some(own) if color >> 24 == 0xFF => own >> 24,
                Some(own) => {
                    let part = (color >> 24) as f32 / 255.0 * ((own >> 24) as f32 / 255.0);
                    (part * 255.0).floor() as u32
                }
                None if t.shadow => color >> 24,
                None => 0,
            };
            let copies = u32::from(shadow_alpha >= SEEN) + u32::from((color >> 24) >= SEEN);
            if copies > 0 {
                if ruthenium_ui::hud::font_of(f, style)
                    .glyph(c)
                    .picture
                    .is_some()
                {
                    expected += copies * (1 + u32::from(style.bold));
                }
                expected += copies * (u32::from(style.strikethrough) + u32::from(style.underlined));
            }
            true
        };
        match &t.line {
            Some(line) => {
                for &(c, style) in &line.chars {
                    if !count_char(c, style) {
                        return false;
                    }
                }
            }
            None => {
                let style = ruthenium_protocol::text::Style::default();
                for c in t.text.chars() {
                    if !count_char(c, style) {
                        return false;
                    }
                }
            }
        }
    }
    expected == emitted_glyphs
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
    /// while `(colour, width, height, scale, texture)` is unchanged.
    vignette_quads: Vec<Quad>,
    vignette_packed: Vec<u8>,
    vignette_key: Option<(u32, u32, u32, u32, u32)>,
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
    /// Pre-serialized quad bytes & run tables for `layout.crosshair`, `layout.under`, `over`,
    /// and `hotbar_atlas_quads`, plus the sub-tick cache key.
    crosshair_packed: PackedQuads,
    under_packed: PackedQuads,
    over_packed: PackedQuads,
    hotbar_atlas_packed: PackedQuads,
    hud_cache_key: Option<HudCacheKey>,
    cache_stats: HudCacheStats,
    nick_rev: u64,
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
    containers: Vec<ContainerPicture>,
    /// Counts the frames ([`Self::stage`]).
    now: u64,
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
    /// Reusable scratch buffer for clipping dialog/toast `over` quads.
    dialog_over_scratch: Vec<Quad>,
    /// Exact snapshot of the last gathered stationary dialog/toast layers, avoiding redundant
    /// `gather_gui_items`, `gui_over`, and quad packing across frames while a toast sits still.
    dialog_cache: Option<DialogCacheKey>,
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
    /// Persistent off-screen cache for Space Style HUD slabs and glyphs, plus live slabs
    /// that sit under overlapping vanilla HUD/item quads.
    space_cache: Option<SpaceLayerCache>,
    /// Since when no module is in the space look.
    space_unused: Option<Instant>,
    space_live_shapes: Vec<ruthenium_ui::modern::Shape>,
    /// Reusable boolean flags marking live vs cached shapes during `update_space_cache`.
    space_shape_live: Vec<bool>,
    /// Pixel AABBs of `extras.items()` gathered this frame, kept for overlap separation.
    extra_item_boxes: Vec<[f32; 4]>,
    /// Scratch pixel AABBs of HUD quads/items sitting between `space.shapes` and `space.glyphs`.
    hud_middle_boxes: Vec<[f32; 4]>,
    /// The items a menu shows over the world ([`crate::Renderer::set_menu_items`]), and
    /// this frame's, gathered by the rectangles they are cut to.
    menu: Vec<MenuItem>,
    menu_drawn: Vec<([i32; 4], GuiItems)>,
    /// Whether the enchanting table screen's book is drawn (a development switch: it is).
    gui_book_shown: bool,
    /// Container screens draw their entities beside the slots, the mount and the
    /// smithing table's armour stand (a dev flag turns them off).
    gui_entity_shown: bool,
    /// The picture on the GPU of the map a container screen shows, one of the level's maps
    /// of `map_store`. (The game gives every map a texture of its own; a screen shows one
    /// at a time.)
    map_picture: Option<MapPicture>,
    map_store: u64,
    /// This frame's pictures ready to draw: the map's id and the texture's index.
    map_ready: Vec<(i32, u32)>,
    /// The decorations' sprites, and whether maps are drawn at all (`--map-pictures`).
    map_decorations: Option<ruthenium_ui::hud::MapDecorationSprites>,
    map_pictures: bool,
    /// F3 + F4's game mode switcher, while it is open.
    game_mode_switcher: Option<ruthenium_ui::hud::GameModeSwitcherView>,
    debug_screen: Option<Box<DebugScreen>>,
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

/// A screen's picture on the GPU, and the frame that wanted it last.
#[derive(Debug)]
struct ContainerPicture {
    name: String,
    texture: TextureId,
    used: std::cell::Cell<u64>,
}

/// The map a container screen shows, on the GPU: its texture, whose it is and which
/// version of its colours.
#[derive(Debug, Clone, Copy)]
struct MapPicture {
    id: i32,
    version: u64,
    texture: TextureId,
}

/// One layer of a dialog's screen, made ready to draw: the quads under its items, its
/// items, and the quads over them (clipped to its scissor).
#[derive(Debug, Default)]
struct DialogPiece {
    /// The layer's scissor, in GUI units: the quads are cut to it already, the items are
    /// as they are drawn.
    clip: Option<[i32; 4]>,
    under: Vec<Quad>,
    under_packed: PackedQuads,
    items: GuiItems,
    has_items: bool,
    over: Vec<Quad>,
    over_packed: PackedQuads,
    glyphs: u32,
}

/// Exact input snapshot of one [`DialogLayer`] used to reuse [`DialogPiece`] across stationary
/// toast and dialog frames without re-shaping text, re-gathering item meshes, or re-packing quads.
#[derive(Debug, Clone, PartialEq)]
struct DialogLayerSnapshot {
    clip: Option<[i32; 4]>,
    under: Vec<Quad>,
    over: Vec<Quad>,
    items: Vec<HudItem>,
    texts: Vec<HudText>,
}

#[derive(Debug, Clone, PartialEq)]
struct DialogCacheKey {
    scale_bits: u32,
    skins_rev: u64,
    pictures_rev: u64,
    lightmap_max: u32,
    glint_visible: bool,
    block_atlas_ready: bool,
    atlas_tex: Option<u32>,
    stacks: Vec<Stack>,
    layers: Vec<DialogLayerSnapshot>,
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

/// The debug screen as last laid out, and what it was laid out from.
#[derive(Debug, Default)]
struct DebugScreen {
    view: DebugScreenView,
    lightmap: Option<Box<[u32; 256]>>,
    size: [u32; 2],
    scale: u32,
    layout: HudLayout,
    quads: Vec<Quad>,
    packed: PackedQuads,
    glyphs: u32,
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
            vignette_packed: Vec::new(),
            vignette_key: None,
            vignette_active: false,
            camera_overlays: crate::camera_overlays::CameraOverlays::new(),
            layout: HudLayout::new(),
            health: HudHealth::default(),
            memory: HudMemory::default(),
            keys_seen: None,
            over: Vec::new(),
            glyphs: 0,
            crosshair_packed: PackedQuads::default(),
            under_packed: PackedQuads::default(),
            over_packed: PackedQuads::default(),
            hotbar_atlas_packed: PackedQuads::default(),
            hud_cache_key: None,
            cache_stats: HudCacheStats::default(),
            nick_rev: 0,
            scale: 0,
            stats: HudStats::default(),
            items: GuiItems::default(),
            hotbar_atlas: None,
            live_hud_items: Vec::new(),
            hotbar_atlas_quads: Vec::new(),
            containers_waiting: containers,
            containers: Vec::new(),
            now: 0,
            resources: None,
            containers_wanted: std::cell::RefCell::new(Vec::new()),
            containers_missing: Vec::new(),
            screen: None,
            dialog: DialogLayers::default(),
            dialog_drawn: Vec::new(),
            dialog_over_scratch: Vec::new(),
            dialog_cache: None,
            dialog_alone: false,
            extras: HudExtras::new(),
            space_next: SpaceLayer::default(),
            space: SpaceLayer::default(),
            space_cache: None,
            space_unused: None,
            space_live_shapes: Vec::new(),
            space_shape_live: Vec::new(),
            extra_item_boxes: Vec::new(),
            hud_middle_boxes: Vec::new(),
            menu: Vec::new(),
            menu_drawn: Vec::new(),
            gui_book_shown: true,
            gui_entity_shown: true,
            map_picture: None,
            map_store: 0,
            map_ready: Vec::new(),
            map_decorations: None,
            map_pictures: true,
            game_mode_switcher: None,
            debug_screen: None,
        }
    }

    /// Whether `Self::gather` needs a fresh `EyeLight::at_eyes` terrain probe for
    /// `(epoch, ticks)`: false on sub-tick frames where `Vignette::update` discards `light`.
    pub fn vignette_needs_light(&self, epoch: u64, ticks: u64) -> bool {
        self.vignette.needs_light(epoch, ticks)
    }

    /// Lays out the debug screen's `view` for the frame just gathered (`None`: nothing of
    /// it shows): anew when it, its size or the light map it shows changed.
    pub fn gather_debug_screen(
        &mut self,
        view: Option<&DebugScreenView>,
        size: [u32; 2],
        params: &HudParams,
        lightmap: &[u32; 256],
        models: &mut BlockEntityRenderer,
        textures: &TextureTable,
    ) {
        let Some(view) = view.filter(|_| self.scale != 0) else {
            self.debug_screen = None;
            return;
        };
        let fits = |max| GuiScale::new(size[0], size[1], max, params.force_unicode).scale;
        let scale = debug_scale(view.scale, self.scale, fits);
        let d = self.debug_screen.get_or_insert_default();
        let light = (view.charts == DebugCharts::Lightmap).then_some(lightmap);
        if d.scale == scale
            && d.size == size
            && d.glyphs != 0
            && d.view == *view
            && d.lightmap.as_deref() == light
        {
            return;
        }
        (d.scale, d.size) = (scale, size);
        d.view.clone_from(view);
        d.lightmap = light.map(|l| Box::new(*l));
        // (`window.getWidth() / newScale`, or the GUI's own size.)
        let of = |v: u32| {
            if scale < self.scale {
                v / scale
            } else {
                v.div_ceil(scale)
            }
        };
        let gui = size.map(|v| of(v) as i32);
        d.layout
            .debug_screen(models.font(), models.lang(), view, gui, lightmap);
        d.quads.clear();
        d.glyphs = models.gui_over(&d.layout, textures, &mut d.quads);
        d.packed.pack_plain(&d.quads);
    }

    /// F3 + F4's game mode switcher for this frame (`None`: it is not open).
    pub fn game_mode_switcher_set(
        &mut self,
        view: Option<&ruthenium_ui::hud::GameModeSwitcherView>,
    ) {
        if self.game_mode_switcher.as_ref() != view {
            self.game_mode_switcher = view.cloned();
            self.hud_cache_key = None;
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
    /// (`shown`): its picture is made the first time, and made again whole when another
    /// map is shown or its colours changed (`MapInstance.updateTextureIfNeeded`); it goes
    /// with the level's maps (`resetData`). `on`: whether maps are drawn at all. Before the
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
            if let Some(m) = self.map_picture.take() {
                textures.destroy(m.texture);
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
        match &mut self.map_picture {
            Some(m) => {
                if (m.id, m.version) == (id, data.colours_version) || !textures.is_ready(m.texture)
                {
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
                    .update(uploads, m.texture, &[(region, &data.rgba())])
                    .is_ok()
                {
                    (m.id, m.version) = (id, data.colours_version);
                }
            }
            None => {
                let made = textures.create_with(
                    uploads,
                    TextureDesc::rgba8(side, side),
                    &[&data.rgba()],
                    Arrival::NextFrame,
                );
                self.map_picture = made.ok().map(|texture| MapPicture {
                    id,
                    version: data.colours_version,
                    texture,
                });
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
        self.hud_cache_key = None;
        self.dialog_cache = None;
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
        self.dialog_cache = None;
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
            piece.over.clear();
            if layer.clip.is_some() {
                self.dialog_over_scratch.clear();
                piece.glyphs =
                    models.gui_over(&layer.layout, textures, &mut self.dialog_over_scratch);
                clipped(&self.dialog_over_scratch, layer.clip, &mut piece.over);
            } else {
                piece.glyphs = models.gui_over(&layer.layout, textures, &mut piece.over);
            }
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
        if let Some(c) = self.containers.iter().find(|c| c.name == name) {
            c.used.set(self.now);
            return textures.is_ready(c.texture).then_some(c.texture.index());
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
    /// texture (`textures/gui/book.png`), and the active Nick Hider swap. Of the textures
    /// only those `screen` shows: each is made when it is first asked for.
    #[allow(clippy::type_complexity)]
    pub fn dialog_parts(
        &mut self,
        screen: DialogKind,
        textures: &TextureTable,
    ) -> Option<(
        &HudSprites,
        &mut DialogLayers,
        Option<u32>,
        Option<u32>,
        Option<&ruthenium_protocol::text::nick::NickSwap>,
    )> {
        let [background, book_texture] = [
            (screen.has_background(), ruthenium_ui::hud::MENU_BACKGROUND),
            (screen == DialogKind::Book, "book"),
        ]
        .map(|(shown, name)| {
            shown
                .then(|| self.container_texture(name, textures))
                .flatten()
        });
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
    /// quads, all of it clipped to each layer's scissor. Reuses the prior gathered pieces
    /// across frames while stationary toasts or dialogs are unchanged.
    #[allow(clippy::too_many_arguments)]
    fn gather_dialog(
        &mut self,
        models: &mut BlockEntityRenderer,
        scale: f32,
        lightmap_max: u32,
        block_atlas: TextureId,
        textures: &TextureTable,
    ) {
        if !self.dialog.shown {
            self.dialog_drawn.clear();
            self.dialog_cache = None;
            return;
        }
        let scale_bits = scale.to_bits();
        let skins_rev = models.skins_revision();
        let pictures_rev = models.pictures_revision();
        let glint_visible = models.glint_visible();
        let block_atlas_ready = textures.is_ready(block_atlas);
        let atlas_tex = self.atlas.as_ref().map(|(t, _)| t.index());
        let layers = self.dialog.layers();
        if let Some(cached) = &self.dialog_cache
            && cached.scale_bits == scale_bits
            && cached.skins_rev == skins_rev
            && cached.pictures_rev == pictures_rev
            && cached.lightmap_max == lightmap_max
            && cached.glint_visible == glint_visible
            && cached.block_atlas_ready == block_atlas_ready
            && cached.atlas_tex == atlas_tex
            && cached.stacks == self.dialog.stacks
            && cached.layers.len() == layers.len()
            && cached.layers.iter().zip(layers).all(|(c, l)| {
                c.clip == l.clip
                    && l.layout.faces.is_empty()
                    && c.under == l.layout.under.quads()
                    && c.over == l.layout.over.quads()
                    && c.items == l.layout.items
                    && c.texts == l.layout.texts()
            })
        {
            return;
        }
        self.dialog_cache = None;
        let n = layers.len();
        self.dialog_drawn.resize_with(n, DialogPiece::default);
        let atlas_info = self.atlas.as_ref().map(|(t, s)| (t.index(), s));
        // (A compass or a clock counts as unsettled.)
        let mut all_cacheable = true;
        let unsettled = models.unsettled();
        for (i, layer) in layers.iter().enumerate() {
            let piece = &mut self.dialog_drawn[i];
            piece.clip = layer.clip;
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
                if piece.items.is_empty() || models.unsettled() != unsettled {
                    all_cacheable = false;
                }
            } else {
                piece.items = GuiItems::default();
            }
            piece.over.clear();
            if layer.clip.is_some() {
                self.dialog_over_scratch.clear();
                piece.glyphs =
                    models.gui_over(&layer.layout, textures, &mut self.dialog_over_scratch);
                clipped(&self.dialog_over_scratch, layer.clip, &mut piece.over);
            } else {
                piece.glyphs = models.gui_over(&layer.layout, textures, &mut piece.over);
            }
            let is_binary_alpha = |tex: u32, uv: [f32; 4]| {
                models.page_binary_alpha(tex)
                    || atlas_info.is_some_and(|(at, s)| tex == at && s.is_atlas_uv_binary_alpha(uv))
            };
            piece.under_packed.pack(&piece.under, is_binary_alpha);
            piece.over_packed.pack(&piece.over, is_binary_alpha);
            if !layer.layout.faces.is_empty()
                || !all_hud_glyphs_cacheable(
                    &layer.layout,
                    models.font(),
                    models.alt_font(),
                    piece.glyphs,
                )
            {
                all_cacheable = false;
            }
        }
        if all_cacheable {
            self.dialog_cache = Some(DialogCacheKey {
                scale_bits,
                skins_rev,
                pictures_rev,
                lightmap_max,
                glint_visible,
                block_atlas_ready,
                atlas_tex,
                stacks: self.dialog.stacks.clone(),
                layers: layers
                    .iter()
                    .map(|l| DialogLayerSnapshot {
                        clip: l.clip,
                        under: l.layout.under.quads().to_vec(),
                        over: l.layout.over.quads().to_vec(),
                        items: l.layout.items.clone(),
                        texts: l.layout.texts().to_vec(),
                    })
                    .collect(),
            });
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
                if self.containers.iter().any(|c| c.name == name)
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
                Ok(texture) => self.containers.push(ContainerPicture {
                    name,
                    texture,
                    used: std::cell::Cell::new(self.now),
                }),
                Err(e) if e.try_again() => {
                    self.containers_waiting.push((name, image));
                    break;
                }
                // (Asked for again, it would be read again only to fail again.)
                Err(e) => {
                    eprintln!("[render] no picture for the {name} screen: {e}");
                    self.containers_missing.push(name);
                }
            }
        }
        self.now += 1;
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
                    let gray: Vec<u8> =
                        image.rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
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
        sprites.set_atlas_coverage(&atlas);
        self.atlas = Some((id, sprites));
        self.hud_cache_key = None;
        self.dialog_cache = None;
    }

    pub fn cache_stats(&self) -> HudCacheStats {
        self.cache_stats
    }

    pub fn stats(&self) -> HudStats {
        self.stats
    }

    /// Lets go of the pictures no screen or overlay was drawn from lately, and says how
    /// many. Each is read again when it is next wanted.
    pub fn let_go_unused(&mut self, textures: &mut TextureTable) -> usize {
        let gone = self.take_unused_containers();
        for &id in &gone {
            textures.destroy(id);
        }
        gone.len() + self.camera_overlays.let_go_unused(textures)
    }

    /// Takes out the screens' pictures not wanted lately, but for the last few: those
    /// opened again and again are there at once.
    fn take_unused_containers(&mut self) -> Vec<TextureId> {
        let mut gone = Vec::new();
        // (Without the packs to read them from they could not come back.)
        while self.containers.len() > CONTAINERS_KEPT && self.resources.is_some() {
            let oldest = (self.containers.iter().enumerate())
                .min_by_key(|(_, c)| c.used.get())
                .filter(|(_, c)| c.used.get() + crate::UNUSED_FRAMES <= self.now)
                .map(|(i, _)| i);
            let Some(i) = oldest else {
                break;
            };
            gone.push(self.containers.swap_remove(i).texture);
        }
        gone
    }

    /// Carries what the HUD counts over time (how dark the vignette is, the hearts'
    /// state) over from the HUD it replaces.
    pub fn continue_from(&mut self, old: &Hud) {
        self.vignette = old.vignette;
        self.health = old.health;
        self.cache_stats = old.cache_stats;
        self.camera_overlays.continue_from(&old.camera_overlays);
    }

    /// Nick Hider's swap of the player's own name in every text the HUD and its screens
    /// lay out, or none.
    pub fn nick_set(&mut self, nick: Option<&ruthenium_protocol::text::nick::NickSwap>) {
        if self.memory.nick() != nick {
            self.nick_rev = self.nick_rev.wrapping_add(1);
            self.hud_cache_key = None;
            self.dialog_cache = None;
        }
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
            .chain(self.space_cache.map(|c| c.target))
            .chain(self.containers.into_iter().map(|c| c.texture))
            .chain(self.map_picture.map(|m| m.texture));
        for id in ids {
            textures.destroy(id);
        }
        atlas_depth
    }

    /// How the chat screen's chat was drawn, if it was since the last call.
    pub fn take_chat_shown(&mut self) -> Option<ChatShown> {
        self.layout.chat_shown.take()
    }

    /// How large the game's parts that modules move were last laid out.
    pub fn parts_shown(&self) -> ruthenium_ui::hud::PartsShown {
        self.layout.parts_shown
    }

    /// No HUD this frame, unless [`Self::gather`] says otherwise.
    pub fn begin(&mut self) {
        self.menu_drawn.clear();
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
            pictures_rev: 0,
            glint_visible: false,
            slots: std::array::from_fn(|_| HotbarSlotState::Empty),
            dirty: false,
            baked: false,
        });
    }

    /// Takes the hotbar item atlas away, if there is one: every hotbar item is then
    /// drawn as a model in each frame, as before there was an atlas.
    pub fn drop_hotbar_atlas(
        &mut self,
        textures: &mut TextureTable,
        retired_depths: &mut Vec<(u64, DepthTarget)>,
        last_frame: u64,
    ) {
        if let Some(old) = self.hotbar_atlas.take() {
            textures.destroy(old.target);
            retired_depths.push((last_frame.saturating_sub(1), old.depth));
        }
    }

    /// Lets go of the images drawn ahead of the window's (the hotbar's items, the space
    /// look's modules, as large as the window): the menus have no HUD. The next world's
    /// frames make them again.
    pub fn drop_targets(
        &mut self,
        textures: &mut TextureTable,
        retired_depths: &mut Vec<(u64, DepthTarget)>,
        last_frame: u64,
    ) {
        self.drop_hotbar_atlas(textures, retired_depths, last_frame);
        if let Some(old) = self.space_cache.take() {
            textures.destroy(old.target);
        }
        self.hud_cache_key = None;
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

    /// Ensures the off-screen Space Style HUD cache target exists at the swapchain's size
    /// and format whenever Space Style shapes or glyphs are queued for this frame. Must be
    /// called before `TextureTable::begin_frame`.
    pub fn prepare_space_cache(
        &mut self,
        format: vk::Format,
        size: [u32; 2],
        textures: &mut TextureTable,
    ) {
        let want = !self.space_next.shapes.is_empty() || !self.space_next.glyphs.is_empty();
        if !want && self.space_cache.is_some() {
            // Kept for a while: a module that shows now and then brings it back.
            let since = *self.space_unused.get_or_insert_with(Instant::now);
            if since.elapsed() >= SPACE_CACHE_KEPT
                && let Some(old) = self.space_cache.take()
            {
                textures.destroy(old.target);
            }
        }
        if !want || size[0] == 0 || size[1] == 0 {
            return;
        }
        self.space_unused = None;
        if self
            .space_cache
            .as_ref()
            .is_some_and(|c| c.width == size[0] && c.height == size[1] && c.format == format)
        {
            return;
        }
        if let Some(old) = self.space_cache.take() {
            textures.destroy(old.target);
        }
        let extent = vk::Extent2D {
            width: size[0],
            height: size[1],
        };
        let Ok(target) = textures.create_target(format, extent) else {
            return;
        };
        self.space_cache = Some(SpaceLayerCache::new(target, format, size));
    }

    /// Takes over the space look's modules as the client drew them for this frame, their
    /// words only where their atlas is `ready`. Whether what the last frame made of them
    /// ([`Self::update_space_cache`]) holds under the same HUD: nothing it reads of them
    /// has changed, and the target is not one made since, with nothing in it yet.
    fn take_space(&mut self, ready: impl FnOnce(TextureId) -> bool) -> bool {
        std::mem::swap(&mut self.space, &mut self.space_next);
        if !self.space.atlas.is_some_and(ready) {
            self.space.glyphs.clear();
            self.space.top_glyphs.clear();
        }
        let (now, last) = (&self.space, &self.space_next);
        let same =
            now.atlas == last.atlas && now.shapes == last.shapes && now.glyphs == last.glyphs;
        self.space_next.clear();
        same && self.space_cache.as_ref().is_some_and(|c| c.baked)
    }

    /// Splits this frame's Space Style slabs/glyphs into live overlapping slabs (drawn under
    /// vanilla HUD/items) vs disjoint cached clusters, computing per-cluster hashes so steady
    /// frames skip baking entirely and updating modules only re-bake their own cluster.
    fn update_space_cache(&mut self, size: [u32; 2], scale_f: f32) {
        self.space_live_shapes.clear();
        let has_space = !self.space.shapes.is_empty() || !self.space.glyphs.is_empty();
        let Some(cache) = self.space_cache.as_mut() else {
            self.space_live_shapes.extend_from_slice(&self.space.shapes);
            return;
        };
        // (One of another size, left from before the window changed, shows nothing.)
        if !has_space || [cache.width, cache.height] != size {
            self.space_live_shapes.extend_from_slice(&self.space.shapes);
            cache.cached_shapes.clear();
            cache.cached_glyphs.clear();
            cache.shape_clusters.clear();
            cache.glyph_clusters.clear();
            cache.clusters.clear();
            cache.blit_quads.clear();
            cache.blit_bytes.clear();
            cache.dirty = SpaceCacheDirty::Clean;
            return;
        }
        // Collect pixel AABBs of HUD quads and 3D items drawn between `space.shapes` and
        // `space.glyphs` so any slab sitting underneath them stays in `space_live_shapes`.
        self.hud_middle_boxes.clear();
        for q in self
            .layout
            .under
            .quads()
            .iter()
            .chain(self.hotbar_atlas_quads.iter())
            .chain(self.over.iter())
        {
            if (q.color >> 24) == 0 {
                continue;
            }
            let r = quad_aabb(q);
            self.hud_middle_boxes.push([
                r[0] * scale_f,
                r[1] * scale_f,
                r[2] * scale_f,
                r[3] * scale_f,
            ]);
        }
        for item in &self.layout.items {
            let x0 = item.x as f32 * scale_f;
            let y0 = item.y as f32 * scale_f;
            self.hud_middle_boxes
                .push([x0, y0, x0 + 16.0 * scale_f, y0 + 16.0 * scale_f]);
        }
        self.hud_middle_boxes
            .extend_from_slice(&self.extra_item_boxes);

        let n_shapes = self.space.shapes.len();
        self.space_shape_live.clear();
        self.space_shape_live.resize(n_shapes, false);
        for (i, s) in self.space.shapes.iter().enumerate() {
            if self
                .hud_middle_boxes
                .iter()
                .any(|&b| rects_overlap_f32(s.rect, b))
            {
                self.space_shape_live[i] = true;
            }
        }
        // Transitively mark any shape overlapping a live shape so painter's order holds.
        let mut propagated = true;
        while propagated {
            propagated = false;
            for i in 0..n_shapes {
                if self.space_shape_live[i] {
                    continue;
                }
                let r = self.space.shapes[i].rect;
                if (0..n_shapes).any(|j| {
                    self.space_shape_live[j] && rects_overlap_f32(r, self.space.shapes[j].rect)
                }) {
                    self.space_shape_live[i] = true;
                    propagated = true;
                }
            }
        }

        cache.cached_shapes.clear();
        for (i, s) in self.space.shapes.iter().enumerate() {
            if self.space_shape_live[i] {
                self.space_live_shapes.push(*s);
            } else {
                cache.cached_shapes.push(*s);
            }
        }
        cache.cached_glyphs.clear();
        cache.cached_glyphs.extend_from_slice(&self.space.glyphs);
        cache.atlas_index = self.space.atlas.map_or(0, TextureId::index);

        let w = size[0] as i32;
        let h = size[1] as i32;
        cache.scratch_rects.clear();
        for s in &cache.cached_shapes {
            if let Some(r) = pad_clamp_rect(s.rect, w, h) {
                cache.scratch_rects.push(r);
            }
        }
        for g in &cache.cached_glyphs {
            if let Some(r) = pad_clamp_rect(g.rect, w, h) {
                cache.scratch_rects.push(r);
            }
        }
        merge_disjoint_rects(&mut cache.scratch_rects);
        if cache.scratch_rects.is_empty() {
            cache.clusters.clear();
            cache.blit_quads.clear();
            cache.blit_bytes.clear();
            cache.dirty = SpaceCacheDirty::Clean;
            return;
        }

        let n_clusters = cache.scratch_rects.len();
        cache.scratch_hashes.clear();
        cache
            .scratch_hashes
            .resize(n_clusters, 0xcbf2_9ce4_8422_2325u64);
        let find_cluster = |rects: &[[i32; 4]], r: [i32; 4]| -> Option<usize> {
            rects
                .iter()
                .position(|c| r[0] >= c[0] && r[1] >= c[1] && r[2] <= c[2] && r[3] <= c[3])
        };
        cache.shape_clusters.clear();
        for s in &cache.cached_shapes {
            let idx = pad_clamp_rect(s.rect, w, h)
                .and_then(|r| find_cluster(&cache.scratch_rects, r))
                .unwrap_or(usize::MAX);
            cache.shape_clusters.push(idx);
            if idx < n_clusters {
                cache.scratch_hashes[idx] = hash_shape(cache.scratch_hashes[idx], s);
            }
        }
        cache.glyph_clusters.clear();
        let atlas_idx = cache.atlas_index;
        for g in &cache.cached_glyphs {
            let idx = pad_clamp_rect(g.rect, w, h)
                .and_then(|r| find_cluster(&cache.scratch_rects, r))
                .unwrap_or(usize::MAX);
            cache.glyph_clusters.push(idx);
            if idx < n_clusters {
                let mut hval = fnv1a_u32(cache.scratch_hashes[idx], atlas_idx);
                hval = hash_glyph(hval, g);
                cache.scratch_hashes[idx] = hval;
            }
        }

        let same_geometry = cache.baked
            && cache.clusters.len() == n_clusters
            && cache
                .clusters
                .iter()
                .zip(cache.scratch_rects.iter())
                .all(|(old, &r)| old.rect == r);
        if same_geometry {
            let mut any_dirty = false;
            for (c, &new_hash) in cache.clusters.iter_mut().zip(cache.scratch_hashes.iter()) {
                c.dirty = c.hash != new_hash;
                c.hash = new_hash;
                any_dirty |= c.dirty;
            }
            cache.dirty = if any_dirty {
                SpaceCacheDirty::Partial
            } else {
                SpaceCacheDirty::Clean
            };
        } else {
            cache.clusters.clear();
            let inv_w = 1.0 / size[0] as f32;
            let inv_h = 1.0 / size[1] as f32;
            let tex = cache.target.index();
            cache.blit_quads.clear();
            for (&rect, &hash) in cache.scratch_rects.iter().zip(cache.scratch_hashes.iter()) {
                cache.clusters.push(SpaceCluster {
                    rect,
                    hash,
                    dirty: true,
                });
                cache.blit_quads.push(Quad {
                    rect: [
                        rect[0] as f32,
                        rect[1] as f32,
                        rect[2] as f32,
                        rect[3] as f32,
                    ],
                    uv: [
                        rect[0] as f32 * inv_w,
                        rect[1] as f32 * inv_h,
                        rect[2] as f32 * inv_w,
                        rect[3] as f32 * inv_h,
                    ],
                    color: 0xFFFF_FFFF,
                    texture: tex,
                    slant: [0.0; 2],
                });
            }
            cache
                .blit_bytes
                .resize(cache.blit_quads.len() * gui::QUAD_BYTES as usize, 0);
            gui::write_quads(&cache.blit_quads, &mut cache.blit_bytes);
            cache.dirty = SpaceCacheDirty::Full;
        }
    }

    /// Re-bakes dirty Space Style HUD clusters into `space_cache.target` before the window
    /// pass. Completely skipped on steady frames (`SpaceCacheDirty::Clean`).
    pub fn bake_space_cache(
        &mut self,
        encoder: &mut Encoder<'_>,
        pipelines: &Pipelines,
        textures: &TextureTable,
        frame_data: &mut FrameData,
    ) {
        let Some(cache) = self.space_cache.as_mut() else {
            return;
        };
        if cache.dirty == SpaceCacheDirty::Clean || pipelines.format() != cache.format {
            return;
        }
        let target_size = [cache.width as f32, cache.height as f32];
        let shape_pipe = PipelineId::Shape.index();
        let text_pipe = PipelineId::Text.index();
        match cache.dirty {
            SpaceCacheDirty::Clean => return,
            SpaceCacheDirty::Full => {
                let mut pass =
                    encoder.texture_pass_cleared(pipelines, textures, cache.target, [0.0; 4]);
                // SAFETY: off-screen `Depth::None` pass matches `Shape` and `Text`
                // pipelines; shapes are flat and `atlas_index` was verified ready in `gather`.
                unsafe {
                    if !cache.cached_shapes.is_empty() {
                        crate::draw_shapes(
                            &mut pass,
                            frame_data,
                            target_size,
                            &cache.cached_shapes,
                            None,
                            [1.0; 2],
                            shape_pipe,
                        );
                    }
                    if !cache.cached_glyphs.is_empty() {
                        crate::draw_glyphs(
                            &mut pass,
                            frame_data,
                            target_size,
                            &cache.cached_glyphs,
                            cache.atlas_index,
                            text_pipe,
                        );
                    }
                }
                pass.finish();
                cache.baked = true;
            }
            SpaceCacheDirty::Partial => {
                let mut pass = encoder.texture_pass_loaded(pipelines, textures, cache.target);
                for (ci, cluster) in cache.clusters.iter().enumerate() {
                    if !cluster.dirty {
                        continue;
                    }
                    pass.clear_color_rect(cluster.rect, [0.0; 4]);
                    if !pass.set_scissor(cluster.rect) {
                        continue;
                    }
                    cache.scratch_shapes.clear();
                    for (si, &sc) in cache.shape_clusters.iter().enumerate() {
                        if sc == ci {
                            cache.scratch_shapes.push(cache.cached_shapes[si]);
                        }
                    }
                    cache.scratch_glyphs.clear();
                    for (gi, &gc) in cache.glyph_clusters.iter().enumerate() {
                        if gc == ci {
                            cache.scratch_glyphs.push(cache.cached_glyphs[gi]);
                        }
                    }
                    // SAFETY: as `Full`, restricted to the cleared scissored cluster.
                    unsafe {
                        if !cache.scratch_shapes.is_empty() {
                            crate::draw_shapes(
                                &mut pass,
                                frame_data,
                                target_size,
                                &cache.scratch_shapes,
                                None,
                                [1.0; 2],
                                shape_pipe,
                            );
                        }
                        if !cache.scratch_glyphs.is_empty() {
                            crate::draw_glyphs(
                                &mut pass,
                                frame_data,
                                target_size,
                                &cache.scratch_glyphs,
                                cache.atlas_index,
                                text_pipe,
                            );
                        }
                    }
                }
                pass.reset_scissor();
                pass.finish();
            }
        }
        for c in &mut cache.clusters {
            c.dirty = false;
        }
        cache.dirty = SpaceCacheDirty::Clean;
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

    /// Updates `vignette_quads`, `vignette_packed`, and `vignette_active` for the current
    /// frame's vignette darkness and GUI size.
    fn update_vignette_quads(&mut self, scale: GuiScale, enabled: bool, textures: &TextureTable) {
        let vignette_colour = self.vignette.colour();
        if let Some(texture) = self
            .vignette_picture
            .filter(|t| enabled && vignette_colour & 0x00FF_FFFF != 0 && textures.is_ready(*t))
        {
            let key = (
                vignette_colour,
                scale.width,
                scale.height,
                scale.scale,
                texture.index(),
            );
            if self.vignette_key != Some(key) {
                build_vignette_quads(
                    &self.vignette_tiles,
                    scale.width as f32,
                    scale.height as f32,
                    scale.scale,
                    vignette_colour,
                    texture.index(),
                    &mut self.vignette_quads,
                );
                self.vignette_packed
                    .resize(self.vignette_quads.len() * gui::QUAD_BYTES as usize, 0);
                if !self.vignette_quads.is_empty() {
                    gui::write_quads(&self.vignette_quads, &mut self.vignette_packed);
                }
                self.vignette_key = Some(key);
            }
            self.vignette_active = !self.vignette_quads.is_empty();
        } else {
            self.vignette_active = false;
        }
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
        let same_space = self.take_space(|a| textures.is_ready(a));
        if !self.atlas.as_ref().is_some_and(|a| textures.is_ready(a.0)) {
            self.extras.clear();
            self.space.clear();
            self.hud_cache_key = None;
            self.dialog_cache = None;
            return;
        }
        let scale = GuiScale::new(size[0], size[1], params.gui_scale, params.force_unicode);
        let skins_rev = models.skins_revision();
        let pictures_rev = models.pictures_revision();
        let glint_visible = models.glint_visible();
        let block_atlas_ready = textures.is_ready(block_atlas);
        let hotbar_atlas_tex = self
            .hotbar_atlas
            .as_ref()
            .filter(|a| a.scale == scale.scale)
            .map(|a| a.target.index());
        self.cache_stats.frames += 1;
        let mut can_cache_inputs = true;
        let stats = &mut self.cache_stats;
        let mut why = |reason| {
            can_cache_inputs = false;
            stats.note(reason);
        };
        for (on, reason) in [
            (chat.is_some(), LaidOut::ChatOpen),
            (container.is_some(), LaidOut::Container),
            (self.extras.has_draws(), LaidOut::ModuleParts),
            (!self.menu.is_empty(), LaidOut::Menu),
            (self.game_mode_switcher.is_some(), LaidOut::GameModes),
        ] {
            if on {
                why(reason);
            }
        }
        moving_parts(frame, partial, params, &self.health, why);
        let using = used_item(frame);
        let candidate_key = HudCacheKey {
            frame: FrameKey::of(frame, &self.health, params.now),
            size,
            gui_scale: params.gui_scale,
            force_unicode: params.force_unicode,
            options: params.options,
            parts: self.extras.parts,
            effects_hide_vanilla: self.extras.effects_hide_vanilla,
            keys_ptr: Arc::as_ptr(keys) as usize,
            lang_ptr: std::ptr::from_ref(models.lang()) as usize,
            nick_rev: self.nick_rev,
            skins_rev,
            pictures_rev,
            lightmap_max,
            glint_visible,
            block_atlas_ready,
            hotbar_atlas_tex,
        };
        let faces_stay = self.layout.faces.is_empty() || models.skins_under_cap();
        if can_cache_inputs && faces_stay && self.hud_cache_key.as_ref() == Some(&candidate_key) {
            self.cache_stats.kept += 1;
            self.extras.clear();
            if !self.live_hud_items.is_empty() {
                models.gather_gui_items(
                    &self.live_hud_items,
                    &frame.hud.slots,
                    scale.scale as f32,
                    using,
                    block_atlas,
                    textures,
                );
                self.items = models.take_gui_items();
            } else {
                self.items = GuiItems::default();
            }
            self.dialog_alone = false;
            self.gather_dialog(
                models,
                scale.scale as f32,
                lightmap_max,
                block_atlas,
                textures,
            );
            self.update_vignette_quads(scale, params.vignette, textures);
            // (The same, they are left alone, with what of them is still to be baked.)
            if !same_space {
                self.update_space_cache(size, scale.scale as f32);
            }
            self.scale = scale.scale;
            return;
        }
        if can_cache_inputs && self.hud_cache_key.is_some() {
            self.cache_stats
                .note(if candidate_key.frame.ticks.is_some() {
                    LaidOut::EveryTick
                } else {
                    LaidOut::Changed
                });
        }
        self.hud_cache_key = None;
        let (_, sprites) = self.atlas.as_ref().expect("checked ready above");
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
        self.hotbar_atlas_quads.clear();
        self.live_hud_items.clear();
        let mut any_hotbar_pending = false;
        if let Some(atlas) = self
            .hotbar_atlas
            .as_mut()
            .filter(|a| a.scale == scale.scale)
        {
            if atlas.lightmap_max != lightmap_max
                || atlas.skins_rev != skins_rev
                || atlas.pictures_rev != pictures_rev
                || atlas.glint_visible != glint_visible
            {
                atlas.invalidate_slots();
                atlas.lightmap_max = lightmap_max;
                atlas.skins_rev = skins_rev;
                atlas.pictures_rev = pictures_rev;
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
                                any_hotbar_pending = true;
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
        self.extra_item_boxes.clear();
        if !self.extras.items().is_empty() {
            let sf = scale.scale as f32;
            for item in self.extras.items() {
                let x0 = item.x * sf;
                let y0 = item.y * sf;
                let side = 16.0 * item.scale * sf;
                self.extra_item_boxes.push([x0, y0, x0 + side, y0 + side]);
            }
            models.gather_extra_items(self.extras.items(), sf, block_atlas, textures);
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
        let unsettled = models.unsettled();
        self.glyphs = models.gui_over(&self.layout, textures, &mut self.over);
        let faces_settled = models.unsettled() == unsettled;
        let (atlas_tex, sprites) = self.atlas.as_ref().expect("checked ready above");
        let atlas_tex_idx = atlas_tex.index();
        let is_binary_alpha = |tex: u32, uv: [f32; 4]| {
            hotbar_atlas_tex == Some(tex)
                || models.page_binary_alpha(tex)
                || (tex == atlas_tex_idx && sprites.is_atlas_uv_binary_alpha(uv))
        };
        self.crosshair_packed
            .pack_uniform_blend(self.layout.crosshair.quads());
        self.under_packed
            .pack(self.layout.under.quads(), is_binary_alpha);
        self.over_packed.pack(&self.over, is_binary_alpha);
        self.hotbar_atlas_packed
            .pack(&self.hotbar_atlas_quads, is_binary_alpha);
        if can_cache_inputs {
            let refused = if any_hotbar_pending
                || (hotbar_atlas_tex.is_none() && !self.layout.items.is_empty())
            {
                Some(LaidOut::ItemsPending)
            } else if !faces_settled {
                Some(LaidOut::Faces)
            } else if frame.hud.survival && !self.health.is_settled(frame.hud.health) {
                Some(LaidOut::Hearts)
            } else if !all_hud_glyphs_cacheable(
                &self.layout,
                models.font(),
                models.alt_font(),
                self.glyphs,
            ) {
                Some(LaidOut::Glyphs)
            } else {
                None
            };
            match refused {
                Some(reason) => self.cache_stats.note(reason),
                None => self.hud_cache_key = Some(candidate_key),
            }
        }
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
                let ready = (self.map_picture).filter(|m| textures.is_ready(m.texture));
                (self.map_ready).extend(ready.map(|m| (m.id, m.texture.index())));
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
            let background =
                self.container_texture(ruthenium_ui::hud::GAME_MODE_SWITCHER_BACKGROUND, textures);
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
        self.gather_dialog(
            models,
            scale.scale as f32,
            lightmap_max,
            block_atlas,
            textures,
        );
        self.update_vignette_quads(scale, params.vignette, textures);
        self.update_space_cache(size, scale.scale as f32);
        self.scale = scale.scale;
    }

    /// Returns `(vignette_texture_index, darkness, hud_px_size)` when the grayscale HUD
    /// vignette is active and eligible to be fused into a fullscreen `WaterOverlay` pass.
    pub(crate) fn vignette_fused(&self) -> Option<(u32, f32, [f32; 2])> {
        if !self.vignette_active || !self.vignette_grayscale || self.vignette_quads.is_empty() {
            return None;
        }
        let (colour, w, h, s, tex) = self.vignette_key?;
        let darkness = (colour & 0xFF) as f32 / 255.0;
        let s = s as f32;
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
        let atlas_info = self.atlas.as_ref().map(|(t, s)| (t.index(), s));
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
                // (and opaque variants where Blend::Opaque is pixel-identical) so HUD quads
                // avoid gui.frag's nonuniformEXT waterfall and skip blending RMW on Intel.
                let is_tex_opaque = |q: &Quad| {
                    (q.color >> 24) == 0xFF
                        && atlas_info.is_some_and(|(at, s)| {
                            q.texture == at && s.is_atlas_uv_binary_alpha(q.uv)
                        })
                };
                let mut i = 0;
                while i < quads.len() {
                    let is_flat = quads[i].texture == NO_TEXTURE || quads[i].is_shape();
                    if is_flat {
                        let opaque = flat_quad_opaque(&quads[i]);
                        let start = i;
                        i += 1;
                        while i < quads.len()
                            && (quads[i].texture == NO_TEXTURE || quads[i].is_shape())
                            && flat_quad_opaque(&quads[i]) == opaque
                        {
                            i += 1;
                        }
                        let mut push = [0u8; 16];
                        push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                        push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                        push[8..12].copy_from_slice(&scale.to_ne_bytes());
                        push[12..16].copy_from_slice(&(first + start as u32).to_ne_bytes());
                        let pipe = if opaque {
                            PipelineId::WorldGuiFlatOpaque
                        } else {
                            PipelineId::WorldGuiFlat
                        };
                        // SAFETY: as below; every quad in this run is untextured or a shape.
                        unsafe {
                            pass.draw(pipe.index(), &push, 6, (i - start) as u32);
                        };
                    } else {
                        let tex = quads[i].texture;
                        let opaque = is_tex_opaque(&quads[i]);
                        let start = i;
                        i += 1;
                        while i < quads.len()
                            && quads[i].texture == tex
                            && !quads[i].is_shape()
                            && is_tex_opaque(&quads[i]) == opaque
                        {
                            i += 1;
                        }
                        let mut push = [0u8; 20];
                        push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                        push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                        push[8..12].copy_from_slice(&scale.to_ne_bytes());
                        push[12..16].copy_from_slice(&(first + start as u32).to_ne_bytes());
                        push[16..20].copy_from_slice(&tex.to_ne_bytes());
                        let pipe = if opaque {
                            PipelineId::WorldGuiUniformOpaque
                        } else {
                            PipelineId::WorldGuiUniform
                        };
                        // SAFETY: as below; every quad in this run shares `tex` with NearestClamp.
                        unsafe {
                            pass.draw(pipe.index(), &push, 6, (i - start) as u32);
                        };
                    }
                }
            } else if pipeline == PipelineId::Crosshair {
                // Route textured crosshair sprites through `CrosshairUniform` (no nonuniformEXT
                // waterfall) while falling back to `Crosshair` for untextured custom crosshairs.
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
                        // SAFETY: `Crosshair` push constants match `gui.vert`.
                        unsafe {
                            pass.draw(PipelineId::Crosshair.index(), &push, 6, (i - start) as u32);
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
                        // SAFETY: `CrosshairUniform` push constants match `gui_uniform.vert/frag`
                        // and `tex` has arrived.
                        unsafe {
                            pass.draw(
                                PipelineId::CrosshairUniform.index(),
                                &push,
                                6,
                                (i - start) as u32,
                            );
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
        let draw_packed = |pass: &mut Pass<'_>,
                           frame_data: &mut FrameData,
                           packed: &PackedQuads,
                           scale: f32|
         -> u32 {
            if packed.count == 0 {
                return 0;
            }
            let Some((first, bytes)) = frame_data.alloc(packed.count, gui::QUAD_BYTES) else {
                return 0;
            };
            bytes.copy_from_slice(&packed.bytes);
            for run in &packed.runs {
                match run.texture {
                    None => {
                        let mut push = [0u8; 16];
                        push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                        push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                        push[8..12].copy_from_slice(&scale.to_ne_bytes());
                        push[12..16].copy_from_slice(&(first + run.start).to_ne_bytes());
                        let pipe = if run.opaque {
                            PipelineId::WorldGuiFlatOpaque
                        } else {
                            PipelineId::WorldGuiFlat
                        };
                        // SAFETY: every quad in this run is untextured or a shape.
                        unsafe {
                            pass.draw(pipe.index(), &push, 6, run.count);
                        };
                    }
                    Some(tex) => {
                        let mut push = [0u8; 20];
                        push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                        push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                        push[8..12].copy_from_slice(&scale.to_ne_bytes());
                        push[12..16].copy_from_slice(&(first + run.start).to_ne_bytes());
                        push[16..20].copy_from_slice(&tex.to_ne_bytes());
                        let pipe = if run.opaque {
                            PipelineId::WorldGuiUniformOpaque
                        } else {
                            PipelineId::WorldGuiUniform
                        };
                        // SAFETY: every quad in this run shares `tex` with NearestClamp.
                        unsafe {
                            pass.draw(pipe.index(), &push, 6, run.count);
                        };
                    }
                }
            }
            packed.count
        };
        let mut packed_drawn = 0u32;
        let mut screen_glyphs = 0;
        if part != HudPart::Screen {
            // Under everything else of the HUD: its picture is smooth, and darkens what is
            // behind it. Only active border strips are drawn so zero interior tiles are skipped.
            if !skip_vignette && self.vignette_active && !self.vignette_quads.is_empty() {
                let count = self.vignette_quads.len() as u32;
                let first_q = self.vignette_quads[0];
                let darkness = (first_q.color & 0xFF) as f32 / 255.0;
                if let Some((first, bytes)) = frame_data.alloc(count, gui::QUAD_BYTES) {
                    bytes.copy_from_slice(&self.vignette_packed);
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
                if quad.texture == NO_TEXTURE {
                    let mut push = [0u8; 16];
                    push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                    push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                    push[8..12].copy_from_slice(&scale.to_ne_bytes());
                    push[12..16].copy_from_slice(&first.to_ne_bytes());
                    let pipe = if flat_quad_opaque(quad) {
                        PipelineId::WorldGuiFlatOpaque
                    } else {
                        PipelineId::WorldGuiFlat
                    };
                    // SAFETY: flat GUI push constants match and the quad is untextured.
                    unsafe { pass.draw(pipe.index(), &push, 6, 1) };
                } else {
                    let mut push = [0u8; 24];
                    push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                    push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                    push[8..12].copy_from_slice(&scale.to_ne_bytes());
                    push[12..16].copy_from_slice(&first.to_ne_bytes());
                    push[16..20].copy_from_slice(&quad.texture.to_ne_bytes());
                    push[20..24].copy_from_slice(&sampler.index().to_ne_bytes());
                    // SAFETY: `gui_overlay.vert/frag` 24-byte push constants match and the
                    // overlay texture has arrived.
                    unsafe { pass.draw(pipeline.index(), &push, 6, 1) };
                }
            }
            if self.crosshair_packed.count > 0
                && let Some((first, bytes)) =
                    frame_data.alloc(self.crosshair_packed.count, gui::QUAD_BYTES)
            {
                bytes.copy_from_slice(&self.crosshair_packed.bytes);
                for run in &self.crosshair_packed.runs {
                    match run.texture {
                        None => {
                            let mut push = [0u8; 16];
                            push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                            push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                            push[8..12].copy_from_slice(&scale.to_ne_bytes());
                            push[12..16].copy_from_slice(&(first + run.start).to_ne_bytes());
                            // SAFETY: `Crosshair` push constants match `gui.vert`.
                            unsafe {
                                pass.draw(PipelineId::Crosshair.index(), &push, 6, run.count);
                            };
                        }
                        Some(tex) => {
                            let mut push = [0u8; 20];
                            push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                            push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                            push[8..12].copy_from_slice(&scale.to_ne_bytes());
                            push[12..16].copy_from_slice(&(first + run.start).to_ne_bytes());
                            push[16..20].copy_from_slice(&tex.to_ne_bytes());
                            // SAFETY: `CrosshairUniform` push constants match `gui_uniform.vert/frag`
                            // and `tex` has arrived.
                            unsafe {
                                pass.draw(
                                    PipelineId::CrosshairUniform.index(),
                                    &push,
                                    6,
                                    run.count,
                                );
                            };
                        }
                    }
                }
                packed_drawn += self.crosshair_packed.count;
            }
            // The space look's slabs that sit under overlapping vanilla HUD/item quads.
            // SAFETY: as the quads'; they sample no texture (they are flat).
            if !self.space_live_shapes.is_empty() {
                unsafe {
                    crate::draw_shapes(
                        pass,
                        frame_data,
                        size,
                        &self.space_live_shapes,
                        None,
                        [1.0; 2],
                        PipelineId::WorldShape.index(),
                    );
                }
            }
            packed_drawn += draw_packed(pass, frame_data, &self.under_packed, scale);
            if self.hotbar_atlas_packed.count > 0
                && self
                    .hotbar_atlas
                    .as_ref()
                    .is_some_and(|a| a.baked && !a.dirty)
            {
                packed_drawn += draw_packed(pass, frame_data, &self.hotbar_atlas_packed, scale);
            }
            if let Some((lightmap, indices)) = shared.filter(|_| !self.items.is_empty()) {
                // Among themselves the items' faces hide each other; drawing in the
                // [0.75, 0.875] depth slice puts them in front of both the world and
                // the hand without a full-screen mid-pass depth clear.
                pass.set_depth_range(0.75, 0.875);
                models.put_gui_items(std::mem::take(&mut self.items));
                // SAFETY: the caller's.
                unsafe { models.draw_gui_items(pass, frame_data, size, lightmap, indices) };
            }
            packed_drawn += draw_packed(pass, frame_data, &self.over_packed, scale);
            // The space look's cached slabs + words over all of the HUD (single premultiplied
            // blit over occupied cluster boxes), and its top layer (HUD editor) over them.
            if let Some(cache) = self
                .space_cache
                .as_ref()
                .filter(|c| c.baked && !c.blit_quads.is_empty())
            {
                let count = cache.blit_quads.len() as u32;
                if let Some((first, bytes)) = frame_data.alloc(count, gui::QUAD_BYTES) {
                    bytes.copy_from_slice(&cache.blit_bytes);
                    let mut push = [0u8; 20];
                    push[0..4].copy_from_slice(&size[0].to_ne_bytes());
                    push[4..8].copy_from_slice(&size[1].to_ne_bytes());
                    push[8..12].copy_from_slice(&1.0f32.to_ne_bytes());
                    push[12..16].copy_from_slice(&first.to_ne_bytes());
                    push[16..20].copy_from_slice(&cache.target.index().to_ne_bytes());
                    // SAFETY: `cache.target` was baked earlier this frame (or a prior one)
                    // and transitioned to `SHADER_READ_ONLY_OPTIMAL`.
                    unsafe {
                        pass.draw(PipelineId::WorldGuiUniformPremul.index(), &push, 6, count);
                    }
                }
            } else if !self.space.glyphs.is_empty() {
                let atlas = self.space.atlas.map_or(0, TextureId::index);
                // SAFETY: `atlas` has arrived (checked in `gather`).
                unsafe {
                    crate::draw_glyphs(
                        pass,
                        frame_data,
                        size,
                        &self.space.glyphs,
                        atlas,
                        PipelineId::WorldText.index(),
                    );
                }
            }
            if !self.space.top_shapes.is_empty() || !self.space.top_glyphs.is_empty() {
                let atlas = self.space.atlas.map_or(0, TextureId::index);
                // SAFETY: as above; top shapes sample no texture.
                unsafe {
                    crate::draw_shapes(
                        pass,
                        frame_data,
                        size,
                        &self.space.top_shapes,
                        None,
                        [1.0; 2],
                        PipelineId::WorldShape.index(),
                    );
                    crate::draw_glyphs(
                        pass,
                        frame_data,
                        size,
                        &self.space.top_glyphs,
                        atlas,
                        PipelineId::WorldText.index(),
                    );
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
                packed_drawn += draw_packed(pass, frame_data, &piece.under_packed, scale);
                if piece.has_items
                    && let Some((lightmap, indices)) = shared
                {
                    let shows = piece
                        .clip
                        .is_none_or(|c| pass.set_scissor(c.map(|v| v * self.scale as i32)));
                    if shows {
                        if dialog_items_drawn {
                            pass.clear_depth();
                        } else {
                            pass.set_depth_range(0.96875, 1.0);
                            dialog_items_drawn = true;
                        }
                        models.put_gui_items(std::mem::take(&mut piece.items));
                        // SAFETY: the caller's.
                        unsafe { models.draw_gui_items(pass, frame_data, size, lightmap, indices) };
                        piece.items = models.take_gui_items();
                    }
                    pass.reset_scissor();
                }
                packed_drawn += draw_packed(pass, frame_data, &piece.over_packed, scale);
                screen_glyphs += piece.glyphs;
            }
        }
        // The debug screen over everything, at its own scale.
        if part != HudPart::UnderScreen
            && let Some(d) = &self.debug_screen
        {
            packed_drawn += draw_packed(pass, frame_data, &d.packed, d.scale as f32);
            screen_glyphs += d.glyphs;
        }
        let hud_glyphs = if part == HudPart::Screen {
            0
        } else {
            self.glyphs
        };
        let stats = HudStats {
            quads: (drawn + packed_drawn).saturating_sub(hud_glyphs + screen_glyphs),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing laid out is left naming the menus' glyph texture, which may be gone by the
    /// next frame that looks.
    #[test]
    fn a_cleared_space_layer_names_no_texture() {
        let mut layer = SpaceLayer {
            atlas: Some(TextureId::MISSING),
            ..SpaceLayer::default()
        };
        layer.clear();
        assert!(layer.atlas.is_none());
    }

    /// Modules that mark or show something now and then keep the HUD from being drawn again
    /// as it was only while they do.
    #[test]
    fn only_what_moves_has_the_hud_laid_out_again() {
        use ruthenium_sim::hud_text::{Overlay, Title};
        use ruthenium_ui::hud::{HitMarkerStyle, SaturationStyle};
        let mut frame = Frame::new(Instant::now(), Arc::default(), Arc::from("x"));
        let mut params = HudParams {
            gui_scale: 0,
            force_unicode: false,
            options: HudOptions::default(),
            vignette: true,
            millis: 0,
            now: Instant::now(),
        };
        let moving = |frame: &Frame, params: &HudParams| {
            let mut out = Vec::new();
            moving_parts(frame, 0.5, params, &HudHealth::default(), |r| out.push(r));
            out
        };
        params.options.hit_marker = Some(HitMarkerStyle::default());
        params.options.saturation = Some(SaturationStyle {
            rim: true,
            held_food: true,
            colour: 0xFFFF_AA00,
        });
        assert_eq!(moving(&frame, &params), []);
        // A hit marked, and its mark gone again (6 ticks).
        frame.hud.ticks = 100;
        frame.hud.hits.last = Some(ruthenium_sim::hits::Landed {
            tick: 98,
            target: 1,
            killed: false,
        });
        assert_eq!(moving(&frame, &params), [LaidOut::HitMarker]);
        frame.hud.ticks = 104;
        assert_eq!(moving(&frame, &params), []);
        // The action bar, whole and then fading, or in the colours of a song.
        let text = Arc::new(ruthenium_protocol::nbt::Tag::String("bar".into()));
        let bar = |time, animated| {
            Some(Overlay {
                text: text.clone(),
                time,
                animated,
            })
        };
        frame.hud.texts.overlay = bar(60, false);
        assert_eq!(moving(&frame, &params), []);
        frame.hud.texts.overlay = bar(20, false);
        assert_eq!(moving(&frame, &params), [LaidOut::ActionBar]);
        frame.hud.texts.overlay = bar(60, true);
        assert_eq!(moving(&frame, &params), [LaidOut::ActionBar]);
        frame.hud.texts.overlay = None;
        // A title fading in, there, and fading out.
        for (time, fades) in [(95, true), (90, false), (21, false), (20, true)] {
            frame.hud.texts.title = Some(Title {
                title: text.clone(),
                subtitle: None,
                time,
                fade_in: 10,
                stay: 70,
                fade_out: 20,
            });
            let expected: &[LaidOut] = if fades { &[LaidOut::Title] } else { &[] };
            assert_eq!(moving(&frame, &params), expected, "{time}");
        }
        frame.hud.texts.title = None;
        // An item in use moves in its slot alone, which is gathered in every frame, and a
        // boss bar by whole units: `FrameKey` has both.
        frame.player.first_person.using = Some(true);
        frame.hud.texts.bosses = Arc::new(vec![boss(0.5)]);
        assert_eq!(moving(&frame, &params), []);
    }

    fn boss(progress: f32) -> ruthenium_sim::hud_text::BossBar {
        let name = Arc::new(ruthenium_protocol::nbt::Tag::String("boss".into()));
        ruthenium_sim::hud_text::BossBar::new(1, name, progress, 0, 0)
    }

    /// A kept HUD goes as soon as something it shows of the frame changes, and stays while
    /// nothing does: from one frame of a tick to the next, and from tick to tick.
    #[test]
    fn a_kept_hud_goes_with_what_it_shows() {
        use ruthenium_sim::hud_text::PlayerList;
        let now = Instant::now();
        let mut frame = Frame::new(now, Arc::default(), Arc::from("x"));
        let key = |frame: &Frame| FrameKey::of(frame, &HudHealth::default(), now);
        // The item used: another slot's, or none, is another HUD; its ticks are not.
        let idle = key(&frame);
        frame.hud.selected = 3;
        assert_eq!(key(&frame), idle);
        frame.player.first_person.using = Some(false);
        frame.player.first_person.use_duration = [32, 72000];
        frame.player.first_person.use_remaining = 30;
        assert_eq!(used_item(&frame), Some((3, 2, 30)));
        let main = key(&frame);
        assert_ne!(main, idle);
        frame.player.first_person.use_remaining = 29;
        assert_eq!(used_item(&frame), Some((3, 3, 29)));
        assert_eq!(key(&frame), main);
        frame.hud.selected = 4;
        assert_ne!(key(&frame), main);
        frame.player.first_person.using = Some(true);
        assert_eq!(key(&frame).using, Some(OFF_HAND));
        frame.player.first_person.using = None;
        assert_eq!(key(&frame), idle);
        // Boss bars: less than a unit is not seen, a unit is, of the last bar as well.
        let bosses = |frame: &mut Frame, progress: &[f32]| {
            frame.hud.texts.bosses = Arc::new(progress.iter().map(|&p| boss(p)).collect());
            key(frame)
        };
        let two = bosses(&mut frame, &[0.5, 0.25]);
        assert_eq!(bosses(&mut frame, &[0.501, 0.25]), two);
        assert_ne!(bosses(&mut frame, &[0.51, 0.25]), two);
        assert_ne!(bosses(&mut frame, &[0.5, 0.26]), two);
        assert_ne!(bosses(&mut frame, &[0.5]), two);
        assert_eq!(bosses(&mut frame, &[]), idle);
        // The player list: hearts blink by the tick, and nothing else in it does.
        for (scores, ticks) in [
            (ListScores::None, false),
            (ListScores::Numbers, false),
            (ListScores::Hearts, true),
        ] {
            frame.hud.texts.players = Some(Arc::new(PlayerList {
                header: None,
                footer: None,
                players: Vec::new(),
                scores,
                faces: true,
            }));
            let before = key(&frame);
            frame.ticks += 1;
            assert_eq!(key(&frame) != before, ticks, "{scores:?}");
        }
        // Whatever else changes on it says so by the revision.
        let before = key(&frame);
        frame.hud_revision += 1;
        assert_ne!(key(&frame), before);
    }

    fn hud() -> Hud {
        let atlas = Atlas {
            def: ruthenium_assets::atlas::ATLASES[0],
            width: 0,
            height: 0,
            max_level: 0,
            levels: Vec::new(),
            sprites: Default::default(),
            animated: Vec::new(),
            warnings: Vec::new(),
        };
        Hud::new(atlas, None, Vec::new())
    }

    /// Of the screens' pictures those shown long ago go, oldest first, and are wanted again
    /// when their screen next opens; the last few stay.
    #[test]
    fn screens_not_shown_lately_give_up_their_pictures() {
        let resources = std::sync::Arc::new(ruthenium_assets::Resources::new(Vec::new()));
        let mut hud = hud().with_resources(Some(resources));
        hud.containers = (0..8u64)
            .map(|i| ContainerPicture {
                name: i.to_string(),
                texture: TextureId::MISSING,
                used: std::cell::Cell::new(i),
            })
            .collect();
        hud.now = crate::UNUSED_FRAMES + 1;
        assert_eq!(hud.take_unused_containers().len(), 2);
        assert!(hud.containers.iter().all(|c| c.used.get() >= 2));
        hud.now += 100;
        assert_eq!(hud.take_unused_containers().len(), 2);
        assert_eq!(hud.containers.len(), CONTAINERS_KEPT);
    }

    /// The space look switched off, then the window resized: what was drawn for the old
    /// size is not laid over the new one, nor when the look is on again before its target
    /// is made anew.
    #[test]
    fn a_space_layer_of_another_size_shows_nothing() {
        for on in [false, true] {
            let mut hud = hud();
            let quad = Quad {
                rect: [0.0, 0.0, 10.0, 10.0],
                uv: [0.0, 0.0, 1.0, 1.0],
                color: !0,
                texture: 0,
                slant: [0.0; 2],
            };
            let mut cache =
                SpaceLayerCache::new(TextureId::MISSING, vk::Format::UNDEFINED, [64, 32]);
            cache.blit_quads.push(quad);
            cache.baked = true;
            hud.space_cache = Some(cache);
            if on {
                hud.space.shapes.push(ruthenium_ui::modern::Shape {
                    rect: quad.rect,
                    fill: [1.0; 4],
                    radius: 0.0,
                    glass: false,
                    highlight: 0.0,
                    refraction: 0.0,
                    bevel: 0.0,
                    image: None,
                    ring: 0.0,
                    paint: None,
                    clip: ruthenium_ui::Clip::NONE,
                });
            }
            hud.update_space_cache([128, 64], 1.0);
            assert!(hud.space_cache.as_ref().unwrap().blit_quads.is_empty());
            assert_eq!(hud.space_live_shapes.len(), usize::from(on));
        }
    }

    /// Modules drawn as in the last frame are told from any others, also when only their
    /// words' atlas came or went; and what was made of them is what would be made again.
    #[test]
    fn unchanged_modules_leave_the_space_layer_as_it_is() {
        use ruthenium_ui::Clip;
        let slab = |x: f32| ruthenium_ui::modern::Shape {
            rect: [x, 0.0, x + 20.0, 10.0],
            fill: [0.0, 0.0, 0.0, 0.5],
            radius: 3.0,
            glass: false,
            highlight: 0.0,
            refraction: 0.0,
            bevel: 0.0,
            image: None,
            ring: 0.0,
            paint: None,
            clip: Clip::NONE,
        };
        let glyph = |u: f32| ruthenium_ui::text::GlyphQuad {
            rect: [4.0, 2.0, 9.0, 8.0],
            uv: [u, 0.0, u + 0.1, 0.1],
            color: [1.0; 4],
            range: 2.0,
            clip: Clip::NONE,
        };
        let atlas = TextureId::of_slot(1);
        let mut hud = hud();
        let size = [64, 32];
        let mut cache = SpaceLayerCache::new(TextureId::MISSING, vk::Format::UNDEFINED, size);
        cache.baked = true;
        hud.space_cache = Some(cache);
        let mut same = |shapes: &[_], glyphs: &[_], atlas, ready| {
            hud.set_space([shapes, &[]], [glyphs, &[]], atlas);
            hud.take_space(|a| a == atlas && ready)
        };
        let (slabs, words) = ([slab(0.0), slab(40.0)], [glyph(0.0)]);
        assert!(!same(&slabs, &words, atlas, true));
        assert!(same(&slabs, &words, atlas, true));
        assert!(!same(&slabs, &words, atlas, false));
        assert!(same(&slabs, &words, atlas, false));
        assert!(!same(&slabs, &words, atlas, true));
        assert!(!same(&slabs, &[glyph(0.2)], atlas, true));
        assert!(!same(&slabs, &words, atlas, true));
        assert!(!same(&slabs, &words, TextureId::of_slot(2), true));
        assert!(!same(&slabs[..1], &words, atlas, true));
        assert!(!same(&[slab(0.0), slab(41.0)], &words, atlas, true));
        // None at all, twice.
        assert!(!hud.take_space(|_| true));
        assert!(hud.take_space(|_| true));
        // The same, but a target made anew, or none.
        hud.space_cache.as_mut().unwrap().baked = false;
        assert!(!hud.take_space(|_| true));
        let cache = hud.space_cache.take();
        assert!(!hud.take_space(|_| true));
        hud.space_cache = cache;

        // The second slab under a quad of the HUD: drawn live, and still so.
        hud.over.push(Quad {
            rect: [45.0, 0.0, 50.0, 5.0],
            uv: [0.0; 4],
            color: !0,
            texture: NO_TEXTURE,
            slant: [0.0; 2],
        });
        let mut made = Vec::new();
        for _ in 0..2 {
            hud.set_space([&slabs, &[]], [&words, &[]], atlas);
            hud.take_space(|_| true);
            hud.update_space_cache(size, 1.0);
            let cache = hud.space_cache.as_mut().unwrap();
            made.push((
                hud.space_live_shapes.clone(),
                cache.cached_shapes.clone(),
                cache.blit_bytes.clone(),
                cache.clusters.iter().map(|c| c.hash).collect::<Vec<_>>(),
            ));
            // (As a bake leaves it.)
            cache.baked = true;
        }
        assert_eq!(made[0].0, [slab(40.0)]);
        assert_eq!(made[0].1, [slab(0.0)]);
        assert_eq!(made[0], made[1]);
    }

    /// A word of a glyph that changes by any one bit is another hash, and so are two beside
    /// each other that change alike (as a glyph's sides do when it moves).
    #[test]
    fn the_space_layers_hash_takes_in_every_bit() {
        let words = [0u32, 5, 0x3F80_0000, 0x8000_0000, u32::MAX, 0x4316_0000];
        let hash = |words: &[u32]| words.iter().fold(7, |h, &w| fnv1a_u32(h, w));
        let mut seen = std::collections::HashSet::from([hash(&words)]);
        for i in 0..words.len() {
            for bit in 0..32 {
                let mut other = words;
                other[i] ^= 1 << bit;
                assert!(seen.insert(hash(&other)), "{i} {bit}");
                if i + 1 < words.len() {
                    other[i + 1] ^= 1 << bit;
                    assert!(seen.insert(hash(&other)), "{i} {bit}, both");
                }
            }
        }
    }

    #[test]
    fn disjoint_rect_merger_unions_transitively_and_sorts() {
        let mut rects = vec![
            [100, 100, 140, 120],
            [10, 10, 30, 30],
            [25, 25, 50, 50],
            [45, 10, 60, 30],
        ];
        merge_disjoint_rects(&mut rects);
        assert_eq!(rects, vec![[10, 10, 60, 50], [100, 100, 140, 120]]);
        assert_eq!(
            pad_clamp_rect([0.2, 0.2, 10.1, 10.1], 100, 100),
            Some([0, 0, 12, 12])
        );
        assert_eq!(pad_clamp_rect([100.0, 100.0, 120.0, 120.0], 50, 50), None);
    }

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
        build_vignette_quads(&tiles, 640.0, 360.0, 3, 0xFFFF_FFFF, 7, &mut quads);
        // Empty interior spans 54x54 cells (>65% of area), emitted as 4 border quads.
        assert_eq!(quads.len(), 4);
        let covered_area: f32 = quads
            .iter()
            .map(|q| (q.rect[2] - q.rect[0]) * (q.rect[3] - q.rect[1]))
            .sum();
        assert!(covered_area < 640.0 * 360.0 * 0.40);
        // Every quad edge in physical pixels (scale=3 -> 1920x1080) is even-pixel aligned
        // and matches its linear UV `px / px_size`.
        for q in &quads {
            for (c, span) in [
                (q.rect[0] * 3.0, 1920.0),
                (q.rect[2] * 3.0, 1920.0),
                (q.rect[1] * 3.0, 1080.0),
                (q.rect[3] * 3.0, 1080.0),
            ] {
                let rounded = c.round();
                assert!((c - rounded).abs() < 1e-3, "non-integer pixel edge {c}");
                assert_eq!(rounded as u32 % 2, 0, "odd pixel edge {rounded}");
                assert!((0.0..=span).contains(&rounded));
            }
            assert!((q.uv[0] - q.rect[0] / 640.0).abs() < 1e-6);
            assert!((q.uv[1] - q.rect[1] / 360.0).abs() < 1e-6);
            assert!((q.uv[2] - q.rect[2] / 640.0).abs() < 1e-6);
            assert!((q.uv[3] - q.rect[3] / 360.0).abs() < 1e-6);
        }
        // Full coverage at 0..width / 0..height when all tiles are active.
        let full = [255u8; VIGNETTE_GRID * VIGNETTE_GRID];
        build_vignette_quads(&full, 640.0, 360.0, 3, 0xFFFF_FFFF, 7, &mut quads);
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].rect, [0.0, 0.0, 640.0, 360.0]);
        assert_eq!(quads[0].uv, [0.0, 0.0, 1.0, 1.0]);
        // Zero darkness emits nothing.
        build_vignette_quads(&tiles, 640.0, 360.0, 3, 0xFF00_0000, 7, &mut quads);
        assert!(quads.is_empty());
    }

    #[test]
    fn vignette_needs_light_only_when_tick_advances_in_same_epoch() {
        let mut v = Vignette {
            darkness: 1.0,
            at: None,
        };
        // First frame of a level discards light (elapsed == 0).
        assert!(!v.needs_light(1, 100));
        v.update(1, 100, DAY);
        // Sub-tick frames of the same tick discard light.
        assert!(!v.needs_light(1, 100));
        // Next tick consumes light.
        assert!(v.needs_light(1, 101));
        v.update(1, 101, DAY);
        assert!(!v.needs_light(1, 101));
        // Epoch change resets elapsed to 0, discarding light.
        assert!(!v.needs_light(2, 200));
    }

    #[test]
    fn packed_quads_coalesces_non_overlapping_runs_and_merges_adjacent_chat_fills() {
        let flat = |x0: f32, y0: f32, x1: f32, y1: f32, color: u32| Quad {
            rect: [x0, y0, x1, y1],
            uv: [0.0; 4],
            color,
            texture: NO_TEXTURE,
            slant: [0.0; 2],
        };
        let tex = |x0: f32, y0: f32, x1: f32, y1: f32, texture: u32| Quad {
            rect: [x0, y0, x1, y1],
            uv: [0.0, 0.0, 1.0, 1.0],
            color: 0xFFFF_FFFF,
            texture,
            slant: [0.0; 2],
        };
        // Lobby-like layout: gui atlas at bottom/top, bossbar text at top, sidebar bg+text on
        // right, 5 stacked chat bg lines + chat text at bottom-left, plus a zero-alpha flat quad.
        let mut quads = vec![
            tex(200.0, 300.0, 290.0, 310.0, 10), // hearts (gui atlas)
            tex(220.0, 12.0, 400.0, 17.0, 10),   // bossbar (gui atlas)
            tex(260.0, 3.0, 360.0, 11.0, 20),    // bossbar text (font page)
            flat(500.0, 100.0, 600.0, 110.0, 0x6600_0000), // sidebar title bg
            flat(500.0, 110.0, 600.0, 200.0, 0x4C00_0000), // sidebar body bg
            tex(504.0, 101.0, 580.0, 109.0, 20), // sidebar title text
            tex(504.0, 112.0, 590.0, 120.0, 20), // sidebar row text
        ];
        // 5 vertically-adjacent chat background fills with identical colour (bottom-left).
        for row in 0..5 {
            let y0 = 200.0 + row as f32 * 9.0;
            quads.push(flat(0.0, y0, 332.0, y0 + 9.0, 0x7F00_0000));
        }
        // Zero-alpha flat quad should be dropped.
        quads.push(flat(0.0, 245.0, 332.0, 254.0, 0x0000_0000));
        // Chat text over the chat backgrounds.
        quads.push(tex(4.0, 201.0, 200.0, 209.0, 20));
        quads.push(tex(4.0, 210.0, 200.0, 218.0, 20));

        let mut packed = PackedQuads::default();
        packed.pack(&quads, |t, _| t == 10 || t == 20);

        // Coalesces to 3 runs: flat bg (3: 2 sidebar + 1 merged chat), font (5), gui_atlas (2),
        // with flat bg strictly preceding font text (and zero-alpha quad dropped).
        assert_eq!(packed.runs.len(), 3, "runs: {:?}", packed.runs);
        let flat_pos = packed
            .runs
            .iter()
            .position(|r| r.texture.is_none() && !r.opaque)
            .expect("flat bg run");
        let font_pos = packed
            .runs
            .iter()
            .position(|r| r.texture == Some(20) && r.opaque)
            .expect("font run");
        let atlas_pos = packed
            .runs
            .iter()
            .position(|r| r.texture == Some(10) && r.opaque)
            .expect("atlas run");
        assert!(flat_pos < font_pos, "chat/sidebar bg must precede text");
        assert_eq!(packed.runs[flat_pos].count, 3);
        assert_eq!(packed.runs[font_pos].count, 5);
        assert_eq!(packed.runs[atlas_pos].count, 2);
        assert_eq!(packed.count, 10);
    }

    #[test]
    fn packed_quads_preserves_exact_order_for_all_overlapping_quad_pairs() {
        let mut seed = 0x1234_5678_9ABC_DEF0u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut quads = Vec::new();
        for idx in 0..80u32 {
            let kind = next() % 5;
            let x0 = (next() % 120) as f32;
            let y0 = (next() % 120) as f32;
            let w = 8.0 + (next() % 40) as f32;
            let h = 8.0 + (next() % 40) as f32;
            let (texture, color, slant) = match kind {
                // Distinct colours so flat merging doesn't combine tagged quads in this order test.
                0 => (NO_TEXTURE, 0x8000_0000 | (idx + 1), [0.0; 2]),
                1 => (NO_TEXTURE, 0xFF00_0000 | (idx + 1), [0.0; 2]),
                2 => (10, 0xFF00_0000 | (idx + 1), [0.0; 2]),
                3 => (20, 0xFF00_0000 | (idx + 1), [2.0, -1.0]),
                _ => (20, 0x8000_0000 | (idx + 1), [0.0; 2]),
            };
            quads.push(Quad {
                rect: [x0, y0, x0 + w, y0 + h],
                uv: [0.0, 0.0, 1.0, 1.0],
                color,
                texture,
                slant,
            });
        }
        let mut packed = PackedQuads::default();
        packed.pack(&quads, |t, _| t == 10 || t == 20);
        assert_eq!(packed.count as usize, quads.len());

        // Recover emitted quad order via unique low-24-bit colour IDs (stored at byte offset 32).
        let stride = gui::QUAD_BYTES as usize;
        let mut pos_of = vec![usize::MAX; quads.len()];
        for emit_pos in 0..packed.count as usize {
            let off = emit_pos * stride;
            let argb = u32::from_ne_bytes(packed.bytes[off + 32..off + 36].try_into().unwrap());
            let id = (argb & 0x00FF_FFFF) as usize - 1;
            assert_eq!(pos_of[id], usize::MAX, "duplicate quad {id}");
            pos_of[id] = emit_pos;
        }
        for i in 0..quads.len() {
            let ai = quad_aabb(&quads[i]);
            for j in (i + 1)..quads.len() {
                if aabb_overlaps(ai, quad_aabb(&quads[j])) {
                    assert!(
                        pos_of[i] < pos_of[j],
                        "overlapping quads {i} and {j} inverted: {} vs {}",
                        pos_of[i],
                        pos_of[j]
                    );
                }
            }
        }
    }

    /// The packer as it was when no two quads of a run could overlap, to compare with: it
    /// holds every quad against all before it.
    fn pack_against_all(
        quads: &[Quad],
        split_opaque: bool,
        is_binary_alpha_tex: impl Fn(u32, [f32; 4]) -> bool,
    ) -> PackedQuads {
        struct Bucket {
            texture: Option<u32>,
            opaque: bool,
            bounds: [f32; 4],
            quads: Vec<Quad>,
            aabbs: Vec<[f32; 4]>,
        }
        let mut buckets: Vec<Bucket> = Vec::new();
        for q in quads {
            let is_flat = q.texture == NO_TEXTURE || q.is_shape();
            if is_flat && !q.is_shape() && (q.color >> 24) == 0 {
                continue;
            }
            let (texture, opaque) = if is_flat {
                (None, split_opaque && flat_quad_opaque(q))
            } else {
                let opaque =
                    split_opaque && (q.color >> 24) == 0xFF && is_binary_alpha_tex(q.texture, q.uv);
                (Some(q.texture), opaque)
            };
            let aabb = quad_aabb(q);
            let barrier = buckets.iter().rposition(|b| {
                aabb_overlaps(b.bounds, aabb) && b.aabbs.iter().any(|&qa| aabb_overlaps(qa, aabb))
            });
            let start = barrier.map_or(0, |b| b + 1);
            if let Some(pos) = buckets[start..]
                .iter()
                .position(|b| b.texture == texture && b.opaque == opaque)
            {
                let b = &mut buckets[start + pos];
                b.bounds = aabb_union(b.bounds, aabb);
                if texture.is_none()
                    && let Some(prev) = b.quads.last_mut()
                    && try_merge_flat(prev, q)
                {
                    if let Some(prev_aabb) = b.aabbs.last_mut() {
                        *prev_aabb = quad_aabb(prev);
                    }
                } else {
                    b.quads.push(*q);
                    b.aabbs.push(aabb);
                }
            } else {
                buckets.insert(
                    start,
                    Bucket {
                        texture,
                        opaque,
                        bounds: aabb,
                        quads: vec![*q],
                        aabbs: vec![aabb],
                    },
                );
            }
        }
        let mut packed = PackedQuads::default();
        for b in buckets {
            let start = packed.count;
            packed.count += b.quads.len() as u32;
            let stride = gui::QUAD_BYTES as usize;
            packed.bytes.resize(packed.count as usize * stride, 0);
            gui::write_quads(&b.quads, &mut packed.bytes[start as usize * stride..]);
            packed.runs.push(PackedQuadRun {
                texture: b.texture,
                opaque: b.opaque,
                start,
                count: b.quads.len() as u32,
            });
        }
        packed
    }

    /// Reads back what `gui::write_quads` wrote.
    fn written(bytes: &[u8]) -> Vec<Quad> {
        // A half-precision float, for the few whole slants used here.
        let whole = |h: u32| {
            let size = (1.0 + (h & 0x3FF) as f32 / 1024.0) * 2f32.powi((h >> 10 & 31) as i32 - 15);
            match h & 0x7FFF {
                0 => 0.0,
                _ if h & 0x8000 != 0 => -size,
                _ => size,
            }
        };
        (bytes.as_chunks::<48>().0.iter())
            .map(|quad| {
                let words = quad.as_chunks::<4>().0;
                let four = |i: usize| [0, 1, 2, 3].map(|j| f32::from_ne_bytes(words[i + j]));
                let [color, texture, _, last] =
                    [8, 9, 10, 11].map(|i| u32::from_ne_bytes(words[i]));
                let pair = [last & 0xFFFF, last >> 16];
                Quad {
                    rect: four(0),
                    uv: four(4),
                    color,
                    texture,
                    slant: if texture == ruthenium_ui::draw::SHAPE_QUAD {
                        pair.map(|p| p as f32)
                    } else {
                        pair.map(whole)
                    },
                }
            })
            .collect()
    }

    /// What covers each unit of a screen of 64 by 64, the lowest first. (Of a flat fill only
    /// its colour counts: it may have been merged with the one beside it.)
    fn layers(quads: &[Quad]) -> Vec<Vec<Quad>> {
        let mut screen = vec![Vec::new(); 64 * 64];
        for q in quads {
            let [x0, y0, x1, y1] = quad_aabb(q).map(|v| v as usize);
            let mut shown = *q;
            if q.texture == NO_TEXTURE {
                shown.rect = [0.0; 4];
            }
            for y in y0..y1 {
                for x in x0..x1 {
                    screen[y * 64 + x].push(shown);
                }
            }
        }
        screen
    }

    #[test]
    fn packed_quads_cover_every_unit_as_before_and_in_the_order_given() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut below = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let binary = |t: u32, _: [f32; 4]| t == 10;
        for round in 0..80 {
            let quads: Vec<Quad> = (0..200)
                .map(|i| {
                    let mut v = |from: u64, n: u64| (from + below(n)) as f32;
                    let (x, y) = (v(8, 40), v(8, 40));
                    // In rows and columns, so that fills lie edge to edge now and then.
                    let (x, y) = ((x / 4.0).floor() * 4.0, (y / 4.0).floor() * 4.0);
                    let rect = [x, y, x + 4.0 * v(1, 2), y + 4.0 * v(1, 2)];
                    let slant = [v(0, 5) - 2.0, v(0, 5) - 2.0];
                    let corners = [0; 4].map(|_| [x + v(0, 9), y + v(0, 9)]);
                    let alpha = [0x0000_0000, 0x8000_0000, 0xFF00_0000][below(3) as usize];
                    let quad = |texture, color, slant| Quad {
                        rect,
                        uv: [if texture == NO_TEXTURE { 0.0 } else { i as f32 }; 4],
                        color,
                        texture,
                        slant,
                    };
                    match below(8) {
                        0..=2 => quad(NO_TEXTURE, alpha | below(2) as u32, [0.0; 2]),
                        3 => Quad::shape(corners, alpha | i, [255, 255, 255, below(2) as u8 * 255]),
                        4 => quad(10, alpha | i, slant),
                        5 => quad(20, alpha | i, slant),
                        _ => quad(10, 0xFF00_0000 | i, [0.0; 2]),
                    }
                })
                .collect();
            let split = round % 4 != 0;
            let mut packed = PackedQuads::default();
            packed.pack_inner(&quads, split, binary);
            let seen: Vec<Quad> = (quads.iter().copied())
                .filter(|q| q.texture != NO_TEXTURE || q.color >> 24 != 0)
                .collect();
            let given = layers(&seen);
            let old = pack_against_all(&quads, split, binary);
            assert!(layers(&written(&old.bytes)) == given, "round {round}");
            let new = written(&packed.bytes);
            assert!(layers(&new) == given, "round {round}");

            // Every quad is in one run, with the pipeline that is right for it.
            let mut next = 0;
            for run in &packed.runs {
                assert_eq!(run.start, next);
                next += run.count;
                for q in &new[run.start as usize..next as usize] {
                    let flat = q.texture == NO_TEXTURE || q.is_shape();
                    let opaque = if flat {
                        flat_quad_opaque(q)
                    } else {
                        q.color >> 24 == 0xFF && binary(q.texture, q.uv)
                    };
                    assert_eq!(run.texture, (!flat).then_some(q.texture));
                    assert_eq!(run.opaque, split && opaque);
                }
            }
            assert_eq!((next, new.len()), (packed.count, packed.count as usize));
        }
    }

    const FONT_PAGE: u32 = 10;
    const GUI_ATLAS: u32 = 20;

    /// The quads of a player list on a server that shows faces: for each player the row, the
    /// face with its hat, a name of 16 letters with their shadows, and the ping's bars.
    fn player_list(players: u32) -> Vec<Quad> {
        let quad = |[x, y]: [f32; 2], [w, h]: [f32; 2], color: u32, texture: u32| Quad {
            rect: [x, y, x + w, y + h],
            uv: [0.0, 0.0, 1.0, 1.0],
            color,
            texture,
            slant: [0.0; 2],
        };
        let ground = quad([0.0, 9.0], [530.0, 182.0], 0x8000_0000, NO_TEXTURE);
        let mut quads = vec![ground];
        for i in 0..players {
            let (x, y) = ((i / 20 * 132) as f32, (10 + i % 20 * 9) as f32);
            quads.push(quad([x, y], [127.0, 8.0], 0x20FF_FFFF, NO_TEXTURE));
            quads.extend([quad([x, y], [8.0, 8.0], 0xFFFF_FFFF, 100 + i); 2]);
            for letter in 0..16 {
                let x = x + 9.0 + letter as f32 * 6.0;
                quads.push(quad([x + 1.0, y + 1.0], [5.0, 7.0], 0xFF3F_3F3F, FONT_PAGE));
                quads.push(quad([x, y], [5.0, 7.0], 0xFFFF_FFFF, FONT_PAGE));
            }
            quads.push(quad([x + 116.0, y], [10.0, 8.0], 0xFFFF_FFFF, GUI_ATLAS));
        }
        quads
    }

    #[test]
    fn a_player_list_is_a_draw_for_each_face_and_three_more() {
        let quads = player_list(80);
        let mut packed = PackedQuads::default();
        packed.pack(&quads, |_, _| true);
        assert_eq!(packed.count as usize, quads.len());
        // The grounds, the names with their shadows and the pings.
        assert_eq!(packed.runs.len(), 80 + 3);
    }

    #[test]
    #[ignore = "a timing: run it alone in a release build, with --nocapture"]
    fn time_packing_player_lists() {
        for players in [20, 80, 320] {
            let quads = player_list(players);
            let mut packed = PackedQuads::default();
            let median = |pack: &mut dyn FnMut()| {
                let mut times: Vec<_> = (0..301)
                    .map(|_| {
                        let from = Instant::now();
                        pack();
                        from.elapsed()
                    })
                    .collect();
                times.sort_unstable();
                times[150]
            };
            let before = median(&mut || {
                std::hint::black_box(pack_against_all(&quads, true, |_, _| true));
            });
            let after = median(&mut || packed.pack(std::hint::black_box(&quads), |_, _| true));
            println!(
                "{players} players, {} quads: {before:?} before, {after:?} now",
                quads.len()
            );
        }
    }
}
