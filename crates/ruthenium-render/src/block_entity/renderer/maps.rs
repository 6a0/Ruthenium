//! The maps in item frames (`ItemFrameRenderer`, `MapRenderer`): a map's picture, what is
//! marked on it and the marks' names.
//!
//! The game gives every map a texture of its own. Here sixteen share one, so a wall of
//! maps takes a draw or two. They are drawn as the text on signs is, which is how the game
//! draws them too (`RenderTypes.text`): lit, but not shaded by the way they face.

use std::collections::BTreeMap;

use ruthenium_gpu::{Arrival, ImageRegion, TextureDesc};
use ruthenium_sim::map::{Decoration, MAP_SIZE, MapData, MapsView};
use ruthenium_ui::hud::MapDecorationSprites;

use super::entities::DEGREES;
use super::*;

/// A map's side in texels.
const SIDE: u32 = MAP_SIZE as u32;
/// Maps on one texture, which is as large as a page of glyphs (the shader counts on it).
const ACROSS: u32 = sign::PAGE / SIDE;
const ON_PAGE: u32 = ACROSS * ACROSS;
/// Textures of maps at most: of more maps in view than they hold, the last are not drawn.
const MAX_PAGES: u32 = 16;
/// Pictures staged in one frame at most (2 MiB).
const STAGED_AT_ONCE: usize = 32;
/// A map not drawn for this many frames may lose its place to another.
const UNSEEN: u64 = 4;
/// The light of a map in a glowing frame (`15728850`).
pub(super) const GLOWING: u32 = 210 | 240 << 8;

/// Where a map's picture is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    place: u32,
    /// Which change of the map's colours was staged last.
    version: Option<u64>,
    /// The frame that can sample it first.
    from: u64,
    /// The frame that wanted it last.
    seen: u64,
}

/// Which map has which place.
#[derive(Debug, Default)]
struct Places {
    held: HashMap<i32, Held>,
    free: Vec<u32>,
    pages: u32,
}

impl Places {
    /// A place for map `id` in frame `now`: a free one, or that of the map unseen for the
    /// longest. Nothing if a page has to be made first, or every place is in use.
    fn take(&mut self, id: i32, now: u64) -> Option<u32> {
        let place = match self.free.pop() {
            Some(place) => place,
            None if self.pages < MAX_PAGES => return None,
            None => {
                let (&old, h) = self.held.iter().min_by_key(|(id, h)| (h.seen, **id))?;
                if h.seen + UNSEEN > now {
                    return None;
                }
                let place = h.place;
                self.held.remove(&old);
                place
            }
        };
        self.held.insert(
            id,
            Held {
                place,
                version: None,
                from: u64::MAX,
                seen: now,
            },
        );
        Some(place)
    }

    /// Another page's places.
    fn add_page(&mut self) {
        let first = self.pages * ON_PAGE;
        self.free.extend((first..first + ON_PAGE).rev());
        self.pages += 1;
    }
}

/// The first column and row of a place on its page.
fn corner(place: u32) -> [u32; 2] {
    let on = place % ON_PAGE;
    [on % ACROSS * SIDE, on / ACROSS * SIDE]
}

/// What is drawn over a map's picture, for one change of the map.
struct Marks {
    version: u64,
    /// Quads, each run in a space of its own within the map's.
    runs: Vec<(Affine, Vec<[u32; GLYPH_WORDS]>)>,
    /// The pictures they need.
    newest: sign::Needs,
}

/// A map to draw this frame.
struct MapRun {
    id: i32,
    /// From the map's space (128 to a side, y down) to blocks from the camera.
    at: Affine,
    light: u32,
    place: u32,
}

/// The pictures of framed maps, and what this frame draws of them.
#[derive(Default)]
pub(super) struct FramedMaps {
    on: bool,
    /// The level's store of maps they are of.
    store: u64,
    /// Counts the frames.
    now: u64,
    pages: Vec<TextureId>,
    places: Places,
    /// The maps whose pictures are missing or out of date.
    wanted: BTreeMap<i32, Arc<MapData>>,
    marks: HashMap<i32, Marks>,
    sprites: Option<MapDecorationSprites>,
    runs: Vec<MapRun>,
    glyphs: CachedGlyphBuf,
}

impl FramedMaps {
    /// Nothing is drawn until it is gathered again.
    pub fn clear_runs(&mut self) {
        self.runs.clear();
    }

    /// The marks are laid out again: in another language or font, or with another name.
    pub fn forget_marks(&mut self) {
        self.marks.clear();
    }

    /// The marks' sprites, from the packs now in use.
    pub fn sprites_set(&mut self, sprites: Option<MapDecorationSprites>) {
        self.sprites = sprites;
        self.forget_marks();
    }

    /// The place of a map's picture, once one can be sampled; asks for the picture if it is
    /// missing or out of date (`MapTextureManager.prepareMapTexture`).
    fn place(&mut self, id: i32, data: &Arc<MapData>) -> Option<u32> {
        let held = self.places.held.get_mut(&id);
        if held
            .as_ref()
            .is_none_or(|h| h.version != Some(data.version))
        {
            self.wanted.entry(id).or_insert_with(|| data.clone());
        }
        let h = held?;
        h.seen = self.now;
        (h.from <= self.now).then_some(h.place)
    }

    /// Stages the pictures the last frame asked for: before the frame's
    /// `UploadRing::record`.
    fn stage(
        &mut self,
        maps: &MapsView,
        on: bool,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
    ) {
        self.on = on;
        self.now += 1;
        if maps.store != self.store {
            // Another level's maps (`MapTextureManager.resetData`).
            for page in self.pages.drain(..) {
                textures.destroy(page);
            }
            self.places = Places::default();
            self.wanted.clear();
            self.marks.clear();
            self.runs.clear();
            self.store = maps.store;
        }
        // (Those not staged now are asked for again by the next frame that draws them.)
        for (id, data) in std::mem::take(&mut self.wanted)
            .into_iter()
            .take(STAGED_AT_ONCE)
        {
            let held = self.places.held.get(&id).map(|h| h.place);
            let Some(place) = held.or_else(|| self.places.take(id, self.now)) else {
                if self.places.pages < MAX_PAGES {
                    let empty = vec![0; (sign::PAGE * sign::PAGE * 4) as usize];
                    if let Ok(page) = textures.create_with(
                        uploads,
                        TextureDesc::rgba8(sign::PAGE, sign::PAGE),
                        &[&empty],
                        Arrival::NextFrame,
                    ) {
                        self.pages.push(page);
                        self.places.add_page();
                    }
                }
                return;
            };
            let [x, y] = corner(place);
            let region = ImageRegion {
                mip: 0,
                x,
                y,
                width: SIDE,
                height: SIDE,
            };
            let page = self.pages[(place / ON_PAGE) as usize];
            if !textures.is_ready(page)
                || textures
                    .update(uploads, page, &[(region, &data.rgba())])
                    .is_err()
            {
                return;
            }
            if let Some(h) = self.places.held.get_mut(&id) {
                if h.version.is_none() {
                    h.from = self.now + 1;
                }
                h.version = Some(data.version);
            }
        }
    }
}

/// The map's space on a frame whose own is `frame`, `out` blocks before its middle, for a
/// frame turned `rotation` times (`ItemFrameRenderer.submit`).
pub(super) fn on_frame(frame: Affine, out: f32, rotation: u8) -> Affine {
    const SCALE: f32 = 1.0 / 128.0;
    frame
        .translate([0.0, 0.0, out])
        .rotate_z((f32::from(rotation % 4 * 2) * 45.0 + 180.0) * DEGREES)
        .scale([SCALE; 3])
        .translate([-64.0, -64.0, -1.0])
}

/// The space of a mark's sprite, from -1 to 1 each way, in the map's.
fn mark_at(d: &Decoration) -> Affine {
    Affine::IDENTITY
        .translate([
            f32::from(d.x) / 2.0 + 64.0,
            f32::from(d.y) / 2.0 + 64.0,
            -0.02,
        ])
        .rotate_z(f32::from(d.rot) * 360.0 / 16.0 * DEGREES)
        .scale([4.0, 4.0, 3.0])
        .translate([-0.125, 0.125, 0.0])
}

impl BlockEntityRenderer {
    /// The sprites of what is marked on maps, from the packs now in use.
    pub fn map_sprites_set(&mut self, sprites: Option<MapDecorationSprites>) {
        self.maps.sprites_set(sprites);
    }

    /// Stages the pictures of the maps in item frames: before the frame's
    /// `UploadRing::record`. `on`: whether maps are drawn at all.
    pub fn maps_stage(
        &mut self,
        maps: &MapsView,
        on: bool,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
    ) {
        self.maps.stage(maps, on, textures, uploads);
    }

    /// The map a framed `item` is drawn as: one whose data the server has sent.
    pub(super) fn framed_map(&self, item: &Stack, maps: &MapsView) -> Option<(i32, Arc<MapData>)> {
        if !self.maps.on || !item.c.work.map_id {
            return None;
        }
        let id = ruthenium_sim::map::map_id(item)?;
        Some((id, maps.get(id)?.clone()))
    }

    /// Draws a map this frame, once its picture is there.
    pub(super) fn add_map(&mut self, id: i32, data: &Arc<MapData>, at: Affine, light: u32) {
        let Some(place) = self.maps.place(id, data) else {
            return;
        };
        if self
            .maps
            .marks
            .get(&id)
            .is_none_or(|m| m.version != data.version)
        {
            let marks = self.lay_out_marks(data);
            self.maps.marks.insert(id, marks);
        }
        self.maps.runs.push(MapRun {
            id,
            at,
            light,
            place,
        });
    }

    /// Lays out what is marked on a map where it hangs in a frame (`MapRenderer.render`
    /// with `showOnlyFrame`).
    fn lay_out_marks(&mut self, data: &MapData) -> Marks {
        let mut marks = Marks {
            version: data.version,
            runs: Vec::new(),
            newest: sign::Needs::default(),
        };
        let shown = data.decorations.iter().filter(|d| d.render_on_frame());
        for (count, d) in shown.enumerate() {
            let name = d.sprite();
            if let Some(sprites) = &self.maps.sprites {
                // (Upside down: the game draws the sprite's first row at the bottom.)
                self.pages.mark(name, || sprites.upside_down(name));
            }
            let sprite = sign::TextQuad {
                place: [-1.0, -1.0, 1.0, 1.0],
                slant: [0.0; 2],
                nearer: count as f32 * -0.001,
                colour: 0xFF_FFFF,
                alpha: u8::MAX,
                ink: sign::Ink::Mark(name),
                around: 0.0,
            };
            let mut add = |at: Affine, quads: &[sign::TextQuad], pages: &mut GlyphPages| {
                let (records, newest) = sign::records(quads, pages, &self.font, false);
                if !records.is_empty() {
                    marks.runs.push((at, records));
                    marks.newest = marks.newest.and(newest);
                }
            };
            add(mark_at(d), &[sprite], &mut self.pages);
            let Some(name) = &d.name else {
                continue;
            };
            let mut line: Vec<(char, Style)> = StyledText::from_nbt_in(name, &*self.lang)
                .spans
                .iter()
                .flat_map(|s| s.text.chars().map(|c| (c, s.style)))
                .collect();
            if let Some(nick) = &self.nick {
                nick.apply(&mut line);
            }
            let width = sign::width(&line, &self.font).ceil();
            if width <= 0.0 {
                continue;
            }
            let scale = (25.0 / width).clamp(0.0, 6.0 / 9.0);
            let at = Affine::IDENTITY
                .translate([
                    f32::from(d.x) / 2.0 + 64.0 - width * scale / 2.0,
                    f32::from(d.y) / 2.0 + 64.0 + 4.0,
                    -0.025,
                ])
                .scale([scale, scale, -1.0])
                .translate([0.0, 0.0, 0.1]);
            let random = &mut self.random;
            let mut layout = sign::TextLayout::default();
            layout.text.push(sign::TextQuad {
                place: [-1.0, -1.0, width, 9.0],
                slant: [0.0; 2],
                nearer: -0.01,
                colour: 0,
                alpha: 0x80,
                ink: sign::Ink::Bar,
                around: 0.0,
            });
            sign::line(
                &mut layout,
                &line,
                &self.font,
                &mut |below| next_random(random, below),
                [0.0; 2],
                0xFF_FFFF,
            );
            add(at, &layout.text, &mut self.pages);
        }
        marks
    }

    /// Draws the maps that were gathered: their pictures, then what is marked on them.
    ///
    /// # Safety
    /// As [`Self::draw`].
    pub(super) unsafe fn draw_maps(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        let FramedMaps {
            runs,
            marks,
            pages,
            glyphs,
            ..
        } = &mut self.maps;
        if runs.is_empty() {
            return;
        }
        // (Those on one texture together.)
        runs.sort_by_key(|r| r.place / ON_PAGE);
        let marked: Vec<(&MapRun, &Marks)> = runs
            .iter()
            .filter_map(|r| Some((r, marks.get(&r.id)?)))
            .filter(|(_, m)| self.pages.arrived(m.newest))
            .collect();
        let max = (GLYPH_BYTES / u64::from(GLYPH.bytes())) as usize;
        let pictures = runs.len().min(max);
        let over: usize = marked
            .iter()
            .flat_map(|(_, m)| &m.runs)
            .map(|(_, glyphs)| glyphs.len())
            .sum();
        let marked = if pictures + over > max {
            self.stats.overflowed += over as u64;
            &[][..]
        } else {
            &marked[..]
        };
        let spaces = pictures + marked.iter().map(|(_, m)| m.runs.len()).sum::<usize>();
        let quads = pictures + if marked.is_empty() { 0 } else { over };
        let slot_idx = frame_data.slot();
        let Some((signs, sign_bytes)) = frame_data.alloc(spaces as u32 * SIGN.words(), 4) else {
            return;
        };
        let Some(slot) = glyphs.ensure(&self.gpu, slot_idx, quads) else {
            return;
        };
        let mut sign_out = sign_bytes.as_chunks_mut::<SIGN_BYTES>().0.iter_mut();
        let bytes = slot.buf.as_mut_slice(quads * GLYPH_RECORD_BYTES);
        let mut glyph_out = bytes.as_chunks_mut::<GLYPH_RECORD_BYTES>().0.iter_mut();
        slot.runs.clear();
        let (mut space, mut quad) = (0u32, 0u32);
        for r in &runs[..pictures] {
            let (Some(sign), Some(glyph)) = (sign_out.next(), glyph_out.next()) else {
                break;
            };
            write_sign_record(sign, &r.at, pack_sign_light(r.light, &self.lightmap_rgb), 0);
            let side = SIDE as f32;
            let record =
                sign::picture_record([0.0, 0.0, side, side], -0.01, corner(r.place), [SIDE; 2]);
            write_glyph(glyph, &record, space);
            let page = pages[(r.place / ON_PAGE) as usize].index();
            push_glyph_tex_run(&mut slot.runs, page, quad);
            space += 1;
            quad += 1;
        }
        let textures = self.pages.textures();
        for (r, m) in marked {
            for (at, glyphs) in &m.runs {
                let Some(sign) = sign_out.next() else {
                    break;
                };
                let light = pack_sign_light(r.light, &self.lightmap_rgb);
                write_sign_record(sign, &r.at.then_inner(*at), light, 0);
                for (g, out) in glyphs.iter().zip(&mut glyph_out) {
                    write_glyph(out, g, space);
                    push_glyph_tex_run(&mut slot.runs, textures[g[GLYPH_PAGE] as usize], quad);
                    quad += 1;
                }
                space += 1;
            }
        }
        let mut push = model_push([lightmap.index(), 0, 0, signs], fog, &view.view_projection);
        // SAFETY: the shared quad indices cover a quad; the slot's buffer is this frame's
        // and holds the records just written.
        unsafe {
            pass.bind_index_buffer(indices.0, indices.1);
            pass.bind_vertex_buffer(slot.buf.raw(), 0);
            for (i, &(tex, start, count)) in slot.runs.iter().enumerate() {
                let p: &[u8] = if i == 0 {
                    push[4..8].copy_from_slice(&tex.to_ne_bytes());
                    &push
                } else {
                    pass.push_constants_at(4, &tex.to_ne_bytes());
                    &[]
                };
                pass.draw_indexed_instances(PipelineId::SignText.index(), p, 6, 0, 0, start, count);
                self.stats.draws += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(m: &Affine, [x, y]: [f32; 2]) -> [f32; 3] {
        m.0.map(|r| r[0] * x + r[1] * y + r[3])
    }

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4)
    }

    #[test]
    fn a_map_fills_the_block_its_frame_hangs_before() {
        // A frame on a wall's south side, seen from the south: west is on the left. Its own
        // middle is the block's here.
        let frame = entities::item_frame_transform(Affine::IDENTITY, 3);
        let map = on_frame(frame, 0.4375, 0);
        let z = at(&map, [64.0, 64.0])[2];
        assert!(
            near(at(&map, [0.0, 0.0]), [-0.5, 0.5, z]),
            "{:?}",
            at(&map, [0.0, 0.0])
        );
        assert!(near(at(&map, [128.0, 128.0]), [0.5, -0.5, z]));
        // Turned once its top left corner is at the top right, and after four turns it is
        // back where it was.
        let turned = on_frame(frame, 0.4375, 1);
        assert!(
            near(at(&turned, [0.0, 0.0]), [0.5, 0.5, z]),
            "{:?}",
            at(&turned, [0.0, 0.0])
        );
        assert!(near(
            at(&on_frame(frame, 0.4375, 4), [0.0, 0.0]),
            [-0.5, 0.5, z]
        ));
    }

    #[test]
    fn a_map_stays_before_its_frame_far_away() {
        // The face of the map's frame (`template_item_frame_map`, 15.001 of 16) lies less
        // than a hundredth of a block behind the map.
        for away in [4.0, 44.0, 200.0, 1000.0] {
            let base = Affine::IDENTITY.translate([0.0, 0.0, -away]);
            let frame = entities::item_frame_transform(base, 3);
            let map = at(&on_frame(frame, 0.4375, 0), [64.0, 64.0])[2];
            let back = frame.translate([0.0, 0.0, 0.4375]);
            assert!(back.0[2][3] * AWAY_FROM_CAMERA < map, "{away}");
        }
    }

    #[test]
    fn maps_unseen_give_up_their_places() {
        let mut p = Places::default();
        let all = (MAX_PAGES * ON_PAGE) as i32;
        let mut places: Vec<u32> = (0..all)
            .map(|id| {
                // A page is made once those before it are full.
                p.take(id, 1).unwrap_or_else(|| {
                    p.add_page();
                    p.take(id, 1).unwrap()
                })
            })
            .collect();
        assert_eq!(places[..2], [0, 1]);
        places.sort_unstable();
        places.dedup();
        assert_eq!(places.len() as i32, all);
        // All were seen just now.
        assert_eq!(p.take(all, 2), None);
        for (id, h) in &mut p.held {
            h.seen = if *id == 7 { 90 } else { 100 };
        }
        assert_eq!(p.take(all, 100), Some(7));
        assert!(!p.held.contains_key(&7));
        assert_eq!(p.take(all + 1, 100), None);
    }

    #[test]
    fn places_do_not_overlap() {
        let mut corners: Vec<[u32; 2]> = (0..ON_PAGE).map(corner).collect();
        assert!(
            corners
                .iter()
                .flatten()
                .all(|c| c + SIDE <= sign::PAGE && c % SIDE == 0)
        );
        corners.sort_unstable();
        corners.dedup();
        assert_eq!(corners.len() as u32, ON_PAGE);
        assert_eq!(corner(ON_PAGE + 5), corner(5));
    }
}
