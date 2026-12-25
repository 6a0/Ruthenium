//! What is drawn on single blocks: the outline of the block the crosshair is on, and the
//! cracks in the blocks being broken (`LevelRenderer.submitBlockOutline` and
//! `submitBlockDestroyAnimation`, `ShapeOutlineFeatureRenderer`,
//! `SheetedDecalTextureGenerator`).

#[cfg(test)]
use ruthenium_assets::model::Layer;
use ruthenium_assets::model::{BakedQuad, ModelPart};
use ruthenium_gpu::{FrameData, Pass, TextureId, TextureTable, UploadRing};
use ruthenium_prepare::exporters::ModelFace;
use ruthenium_shaders::interface::{CRACK, LINE, OUTLINE_BOX};
use ruthenium_sim::blocks::{offset as block_offset, seed};
use ruthenium_sim::scene::{Frame, Terrain};

use crate::Made;
use crate::atmosphere::Fog;
use crate::block_entity::affine::Affine;
use crate::block_entity::renderer::{MODEL_PUSH_BYTES, model_push};
use crate::pipelines::PipelineId;
use crate::sky::SkyImage;
use crate::terrain::View;
use crate::terrain::table::{BlockTable, StateInfo};
use crate::terrain::world::write_world;
use crate::terrain_vertex::{position_code, position_of};

/// How many stages of breaking there are, each with a picture of its own.
pub const STAGES: usize = 10;
/// The outline's colour: black, two fifths opaque (red in the low byte).
const OUTLINE: u32 = 102 << 24;
/// High Contrast Block Outlines (`LevelRenderer.submitBlockOutline`): the outline in
/// cyan (-11010079), over the same edges in opaque black 7 pixels wide
/// (`secondaryBlockOutline`).
const OUTLINE_HIGH_CONTRAST: u32 = 0xFFE1_FF57;
const OUTLINE_UNDER: u32 = 0xFF00_0000;
const UNDER_WIDTH: f32 = 7.0;

/// The Block Overlay module's outline, in place of the game's while it is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockOverlay {
    /// The edges' colour (`0xAARRGGBB`); `None`: no edges.
    pub outline: Option<u32>,
    /// The edges' width, as a share of the game's.
    pub width: f32,
    /// The colour the faces of the block's shape are tinted (`0xAARRGGBB`), if they are.
    pub fill: Option<u32>,
    /// Drawn over what is in front of it, after everything of the world.
    pub through: bool,
}

/// `0xAARRGGBB` as the shaders read a colour: red in the low byte.
fn abgr(argb: u32) -> u32 {
    (argb & 0xFF00_FF00) | ((argb >> 16) & 0xFF) | ((argb & 0xFF) << 16)
}

/// How the outline's edges are drawn, in order: a width and a colour for each time they
/// are (with High Contrast Block Outlines, wide and black, then cyan; with the Block
/// Overlay module, as it says, once or not at all). With both, the module's colour and
/// width are the player's and stay; High Contrast adds its wide black under them, as
/// much wider as the module's edges are (none under no edges).
fn stroke_styles(
    width: f32,
    high_contrast: bool,
    overlay: Option<&BlockOverlay>,
) -> [Option<(f32, u32)>; 2] {
    if let Some(o) = overlay {
        let under = (high_contrast && o.outline.is_some())
            .then_some((UNDER_WIDTH * o.width, OUTLINE_UNDER));
        return [under, o.outline.map(|c| (width * o.width, abgr(c)))];
    }
    let colour = if high_contrast {
        OUTLINE_HIGH_CONTRAST
    } else {
        OUTLINE
    };
    [
        high_contrast.then_some((UNDER_WIDTH, OUTLINE_UNDER)),
        Some((width, colour)),
    ]
}

/// What is drawn of the outline's edges, in order: each edge's width and colour, all of
/// the edges in the first style, then in the second.
fn outline_strokes(
    lines: &[[[f32; 3]; 2]],
    styles: [Option<(f32, u32)>; 2],
) -> impl Iterator<Item = (&[[f32; 3]; 2], f32, u32)> {
    styles
        .into_iter()
        .flatten()
        .flat_map(move |(width, colour)| lines.iter().map(move |l| (l, width, colour)))
}
/// A block's cracks are drawn as far as this from the camera, in blocks, squared.
const CRACKS_WITHIN: f64 = 1024.0;
/// Quads of cracks drawn in a frame at most.
const MAX_CRACKS: usize = 4096;
/// Bytes of the frame's data left for what is drawn after these.
const RESERVED: u64 = 256 << 10;

/// How wide the outline's lines are, in pixels, on a target so wide
/// (`Window.getAppropriateLineWidth`).
pub(crate) fn line_width(target_width: f32) -> f32 {
    (target_width / 1920.0 * 2.5).max(2.5)
}

/// Where the cracks' picture is read for a point of a face that looks towards
/// `direction` (a `Direction` ordinal), `at` in blocks from the block's corner
/// (`SheetedDecalTextureGenerator` at a scale of one: the picture lies once over each
/// face of a whole block, and repeats beyond it).
pub(crate) fn crack_uv(direction: u8, [x, y, z]: [f32; 3]) -> [f32; 2] {
    match direction {
        // Down, up.
        0 => [x, -z],
        1 => [x, z],
        // North, south.
        2 => [-x, -y],
        3 => [x, -y],
        // West, east.
        4 => [-z, -y],
        _ => [z, -y],
    }
}

/// When in a frame something of this is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum When {
    /// With what is solid: the cracks in blocks that are not seen through.
    Solid,
    /// Before the terrain that is seen through: the outline of a block that is not, and
    /// the cracks in those that are.
    BeforeTranslucent,
    /// After it: the outline of a block that is seen through.
    AfterTranslucent,
    /// After everything of the world, the hands and the screen's effects: the debug
    /// screen's 3D crosshair (`GameRenderer.renderLevel`'s last draw).
    Last,
}

/// The debug screen's 3D crosshair (`DebugCrosshairRenderer`): the world's three axes
/// from a point a block ahead of the eye (`translate(0, 0, -1)`, then the camera's turn,
/// so the axes are the world's), as long as a hundredth of a block times the GUI scale:
/// first all three black and 4 pixels wide, then over them east red, up green and south
/// light blue, 2 pixels wide (`LINES`, then `LINES_DEPTH_BIAS`). `forward` is the
/// direction the camera looks along.
pub(crate) fn debug_crosshair_lines(
    forward: [f32; 3],
    gui_scale: u32,
) -> [crate::hitboxes::ExtraLine; 6] {
    let length = 0.01 * gui_scale as f32;
    let axis = |i: usize| {
        let mut to = forward;
        to[i] += length;
        [forward, to]
    };
    let line = |i: usize, width: f32, argb: u32| crate::hitboxes::ExtraLine {
        ends: axis(i),
        width,
        abgr: abgr(argb),
    };
    [
        line(0, 4.0, 0xFF00_0000),
        line(1, 4.0, 0xFF00_0000),
        line(2, 4.0, 0xFF00_0000),
        line(0, 2.0, 0xFFFF_0000),
        line(1, 2.0, 0xFF00_FF00),
        line(2, 2.0, 0xFF7F_7FFF),
    ]
}

/// What the last frame drew.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkStats {
    /// Edges of the outline.
    pub lines: u32,
    /// Quads of cracks, and the blocks they are on.
    pub cracks: u32,
    pub cracked: u32,
}

/// One quad of cracks: its stage, then its record's words.
type Crack = (u8, [f32; 20]);

/// See the module docs.
#[derive(Debug)]
pub(crate) struct BlockMarks {
    /// The stages' pictures.
    stages: [Option<TextureId>; STAGES],
    show_outline: bool,
    /// High Contrast Block Outlines.
    high_contrast: bool,
    overlay: Option<BlockOverlay>,
    /// The outline's edges, each from the camera, and whether its block is seen through.
    lines: Vec<[[f32; 3]; 2]>,
    /// Extra depth-tested world lines drawn before translucent terrain (e.g. entity hitboxes).
    extra_lines: Vec<crate::hitboxes::ExtraLine>,
    /// World lines drawn over everything after the translucent terrain (F3 + G's
    /// section box, an always-on-top gizmo's).
    on_top_lines: Vec<crate::hitboxes::ExtraLine>,
    /// The debug screen's 3D crosshair while it shows ([`debug_crosshair_lines`]), with
    /// the view it is drawn in.
    debug_crosshair: Option<([crate::hitboxes::ExtraLine; 6], [f32; 16])>,
    /// The Block Overlay's fill tints each box of a shape alone, its inner faces too (a
    /// development switch: it tints the shape's surface once).
    fill_each_box: bool,
    /// The boxes of its shape, each its two corners from the camera, while they are
    /// filled.
    boxes: Vec<[[f32; 3]; 2]>,
    outline_translucent: bool,
    width: f32,
    /// The cracks in blocks that are not seen through, and in those that are.
    cracks: [Vec<Crack>; 2],
    /// The frame's world record and matrix, once something was drawn.
    records: Option<(u32, u32)>,
    stats: MarkStats,
}

/// Whether the stages are all one texture, the sheet of them [`BlockMarks::make_stages`]
/// makes on a texture table of few slots: then each is read in its part of it.
fn one_sheet(stages: &[Option<TextureId>; STAGES]) -> bool {
    stages[0].is_some() && stages.iter().all(|s| *s == stages[0])
}

/// Destroys the stages' pictures: ten textures, or the one they all are.
pub(crate) fn destroy_stages(textures: &mut TextureTable, stages: [Option<TextureId>; STAGES]) {
    let each = if one_sheet(&stages) { 1 } else { STAGES };
    for id in stages.into_iter().take(each).flatten() {
        textures.destroy(id);
    }
}

/// Moves a quad of cracks ([`Crack`]'s words, whose last eight are its corners' `u` and
/// `v`) to its stage's part of the sheet of them, the stages one under the other.
///
/// The picture repeats over a block's faces, and a quad reads it anywhere (`v` is `-y`
/// on a side): the quad is moved by whole pictures to where its `v` begins in 0..1.
/// One that is taller than a block is cut off there instead of repeating.
fn sheet_v(words: &mut [f32; 20], stage: u8) {
    let v = |words: &[f32; 20], n: usize| words[13 + n * 2];
    let least = (0..4).map(|n| v(words, n)).fold(f32::INFINITY, f32::min);
    let whole = (least + 1.0e-4).floor();
    for n in 0..4 {
        let within = (v(words, n) - whole).clamp(0.0, 1.0 - 1.0 / 1024.0);
        words[13 + n * 2] = (f32::from(stage) + within) / STAGES as f32;
    }
}

impl BlockMarks {
    /// Puts the stages' pictures on the GPU: `pictures` in their order, as far as there
    /// are any (see [`Made::picture`]: a full upload ring or texture table is an error,
    /// the textures made so far in `made`).
    pub(crate) fn make_stages(
        made: &mut Made,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        pictures: &[SkyImage],
    ) -> Result<[Option<TextureId>; STAGES], ruthenium_gpu::Error> {
        let mut stages = [None; STAGES];
        // On a table of few slots the stages are one picture, one under the other, if they
        // can be: nine slots less ([`sheet_v`]).
        let few_slots = textures.few_slots();
        let all: Vec<&SkyImage> = pictures.iter().collect();
        let sheet = (few_slots && all.len() == STAGES)
            .then(|| crate::sky::sheet_of(&all, 1, textures.max_dimension()))
            .flatten();
        if let Some(sheet) = sheet {
            return Ok([made.picture(textures, uploads, Some(&sheet))?; STAGES]);
        }
        for (stage, i) in stages.iter_mut().zip(pictures) {
            *stage = made.picture(textures, uploads, Some(i))?;
        }
        Ok(stages)
    }

    /// Takes the stages' textures ([`Self::make_stages`]).
    pub(crate) fn new(stages: [Option<TextureId>; STAGES]) -> BlockMarks {
        BlockMarks {
            stages,
            show_outline: true,
            high_contrast: false,
            overlay: None,
            lines: Vec::new(),
            extra_lines: Vec::new(),
            on_top_lines: Vec::new(),
            debug_crosshair: None,
            fill_each_box: false,
            boxes: Vec::new(),
            outline_translucent: false,
            width: 2.5,
            cracks: [Vec::new(), Vec::new()],
            records: None,
            stats: MarkStats::default(),
        }
    }

    pub fn set_outline(&mut self, on: bool) {
        self.show_outline = on;
    }

    /// High Contrast Block Outlines (`highContrastBlockOutline`).
    pub fn set_high_contrast(&mut self, on: bool) {
        self.high_contrast = on;
    }

    /// The Block Overlay module's outline (`None`: the game's).
    pub fn set_overlay(&mut self, overlay: Option<BlockOverlay>) {
        self.overlay = overlay;
    }

    /// Replaces the extra depth-tested world lines (such as entity hitboxes) for this frame.
    pub fn set_extra_lines(&mut self, lines: impl FnOnce(&mut Vec<crate::hitboxes::ExtraLine>)) {
        self.extra_lines.clear();
        lines(&mut self.extra_lines);
    }

    /// F3 + G's chunk borders for this frame: `gather` adds to the extra depth-tested
    /// lines (after [`Self::set_extra_lines`]) and to the lines over everything.
    pub fn chunk_borders_set(
        &mut self,
        gather: impl FnOnce(&mut Vec<crate::hitboxes::ExtraLine>, &mut Vec<crate::hitboxes::ExtraLine>),
    ) {
        self.on_top_lines.clear();
        gather(&mut self.extra_lines, &mut self.on_top_lines);
    }

    /// Whether the Block Overlay's fill tints each box of a shape alone, as before the
    /// shape was tinted once (development: off unless said).
    pub fn fill_each_box_set(&mut self, on: bool) {
        self.fill_each_box = on;
    }

    /// The debug screen's 3D crosshair this frame: the camera's forward direction, the
    /// GUI scale and the hands' view while it shows, else `None`.
    pub fn debug_crosshair_set(&mut self, at: Option<([f32; 3], u32, &View)>) {
        self.debug_crosshair = at.map(|(forward, scale, seen)| {
            (debug_crosshair_lines(forward, scale), seen.view_projection)
        });
    }

    /// Mutable access to the extra depth-tested world lines for this frame.
    #[cfg(test)]
    pub fn extra_lines_mut(&mut self) -> &mut Vec<crate::hitboxes::ExtraLine> {
        &mut self.extra_lines
    }

    /// Takes a resource reload's pictures of the stages in place of the ones it has
    /// (destroyed).
    pub(crate) fn replace_pictures(
        &mut self,
        textures: &mut TextureTable,
        stages: [Option<TextureId>; STAGES],
    ) {
        destroy_stages(textures, std::mem::replace(&mut self.stages, stages));
    }

    pub fn stats(&self) -> MarkStats {
        self.stats
    }

    /// A frame with nothing to draw.
    pub fn gather_nothing(&mut self) {
        self.lines.clear();
        self.extra_lines.clear();
        self.on_top_lines.clear();
        self.boxes.clear();
        self.cracks.iter_mut().for_each(Vec::clear);
        self.records = None;
        self.stats = MarkStats::default();
    }

    /// Gathers the frame's outline and cracks, as seen from `camera` by `view` on a
    /// target `target_width` pixels wide.
    pub fn gather(
        &mut self,
        frame: &Frame,
        terrain: &Terrain,
        table: &BlockTable,
        camera: [f64; 3],
        view: &View,
        target_width: f32,
    ) {
        self.gather_nothing();
        self.width = line_width(target_width);
        let mut parts: Vec<&ModelPart> = Vec::new();
        if let Some(target) = frame.player.target.as_ref().filter(|_| self.show_outline) {
            let from: [f32; 3] =
                std::array::from_fn(|i| (f64::from(target.pos[i]) - camera[i]) as f32);
            self.lines.extend(
                target
                    .edges
                    .iter()
                    .map(|ends| ends.map(|p| std::array::from_fn(|i| from[i] + p[i]))),
            );
            if self.overlay.is_some_and(|o| o.fill.is_some()) {
                self.boxes.extend(target.boxes.iter().map(|b| {
                    [
                        std::array::from_fn(|i| from[i] + b[i]),
                        std::array::from_fn(|i| from[i] + b[3 + i]),
                    ]
                }));
            }
            parts_of(table, target.state, target.pos, &mut parts);
            self.outline_translucent = is_translucent(&parts);
        }
        for &(pos, stage) in &frame.breaking {
            let away: f64 = (0..3)
                .map(|i| (f64::from(pos[i]) + 0.5 - camera[i]).powi(2))
                .sum();
            if away > CRACKS_WITHIN || usize::from(stage) >= STAGES {
                continue;
            }
            let Some(state) = terrain.probe(pos).map(|p| u32::from(p.block)) else {
                continue;
            };
            let info = table.state(state);
            if info.flags & StateInfo::DRAWN == 0 {
                continue;
            }
            parts_of(table, state, pos, &mut parts);
            // Where the block is in its section, as the mesher has it, and the
            // section's corner from the camera's block.
            let mut base: [f32; 3] = pos.map(|c| (c & 15) as f32);
            if info.offset != 0 {
                let o = table.offsets[usize::from(info.offset)];
                let d = block_offset(pos, o.vertical, o.max_horizontal, o.max_vertical);
                for a in 0..3 {
                    base[a] += d[a] as f32;
                }
            }
            let origin: [f32; 3] =
                std::array::from_fn(|i| (((pos[i] >> 4) << 4) - view.block[i]) as f32);
            let into = &mut self.cracks[usize::from(is_translucent(&parts))];
            let before = into.len();
            let mut visited = 0usize;
            for quad in parts.iter().flat_map(|p| p.all()) {
                visited += 1;
                if into.len() >= MAX_CRACKS || visited > MAX_CRACKS * 4 {
                    break;
                }
                if let Some(words) = crack_words(quad, base, origin) {
                    into.push((stage, words));
                }
            }
            self.stats.cracks += (into.len() - before) as u32;
            self.stats.cracked += u32::from(into.len() > before);
        }
        self.stats.lines = self.lines.len() as u32;
    }

    /// Projects the decal in block space after the part (for example a chest lid) has moved.
    pub fn add_model_block<'a>(
        &mut self,
        stage: u8,
        parts: impl Iterator<Item = (bool, Affine, &'a [ModelFace])>,
        origin: [f32; 3],
        view: &View,
    ) {
        if usize::from(stage) >= STAGES {
            return;
        }
        let mut count = 0;
        for (translucent, transform, faces) in parts {
            let into = &mut self.cracks[usize::from(translucent)];
            let faces = &faces[..faces.len().min(MAX_CRACKS.saturating_sub(into.len()))];
            into.extend(
                faces
                    .iter()
                    .map(|face| (stage, model_crack(face, transform, origin, view.offset))),
            );
            count += faces.len() as u32;
        }
        self.stats.cracks += count;
        self.stats.cracked += u32::from(count > 0);
    }

    /// Whether the outline is drawn after the terrain that is seen through: its block is
    /// seen through, or it is drawn over what is in front of it (after everything).
    fn outline_late(&self) -> bool {
        self.outline_translucent || self.overlay.is_some_and(|o| o.through)
    }

    /// What needs to be drawn at `when`: the crack bucket (if non-empty), whether the block
    /// outline draws, and whether depth-tested extra lines (entity hitboxes) draw.
    fn plan(&self, when: When) -> (Option<usize>, bool, bool) {
        let late = self.outline_late();
        let (cracks, outline) = match when {
            When::Solid => (Some(0), false),
            When::BeforeTranslucent => (Some(1), !late),
            When::AfterTranslucent => (None, late),
            When::Last => (None, false),
        };
        let cracks = cracks.filter(|&of| !self.cracks[of].is_empty());
        let outline = outline && !(self.lines.is_empty() && self.boxes.is_empty());
        let extra = when == When::BeforeTranslucent && !self.extra_lines.is_empty();
        (cracks, outline, extra)
    }

    /// Whether the lines over everything are drawn `when`: after the translucent
    /// terrain, as vanilla's always-on-top gizmos come after its level's features.
    fn chunk_borders_on_top_at(&self, when: When) -> bool {
        when == When::AfterTranslucent && !self.on_top_lines.is_empty()
    }

    /// Draws what of the gathered is drawn `when`, into `pass`, in `fog`; `size` is the
    /// target's, in pixels.
    ///
    /// # Safety
    /// `pass` is of the frame being recorded, whose `UploadRing::record` has run, and has
    /// a depth attachment.
    /// Whether the [`When::Last`] pass has anything to draw (e.g. F3 debug crosshair or
    /// chunk borders on top).
    pub fn has_last(&self) -> bool {
        self.chunk_borders_on_top_at(When::Last) || self.debug_crosshair.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        textures: &TextureTable,
        view: &View,
        fog: &Fog,
        size: [f32; 2],
        when: When,
    ) {
        let (cracks, outline, extra) = self.plan(when);
        let on_top = self.chunk_borders_on_top_at(when);
        let crosshair = self.debug_crosshair.filter(|_| when == When::Last);
        if cracks.is_none() && !outline && !extra && !on_top && crosshair.is_none() {
            return;
        }
        let records = match self.records {
            Some(r) => r,
            None => {
                let Some(r) = write_world(frame_data, view, [1.0; 2], TextureId::MISSING) else {
                    return;
                };
                self.records = Some(r);
                r
            }
        };
        let room = |frame_data: &FrameData, bytes: u32| {
            ((frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
                / u64::from(bytes)) as usize
        };
        if let Some(of) = cracks {
            let list = &mut self.cracks[of];
            // One draw per stage across terrain and block entities.
            list.sort_unstable_by_key(|c| c.0);
            let count = list.len().min(room(frame_data, CRACK.bytes()));
            if let Some((first, bytes)) = frame_data
                .alloc(count as u32 * CRACK.words(), 4)
                .filter(|_| count > 0)
            {
                let sheet = one_sheet(&self.stages);
                for ((stage, words), record) in list.iter().zip(bytes.as_chunks_mut::<80>().0) {
                    let mut words = *words;
                    if sheet {
                        sheet_v(&mut words, *stage);
                    }
                    for (word, out) in words.iter().zip(record.as_chunks_mut::<4>().0) {
                        *out = word.to_ne_bytes();
                    }
                }
                let mut at = 0;
                while at < count {
                    let stage = list[at].0;
                    let run = list[at..count].iter().take_while(|c| c.0 == stage).count();
                    if let Some(picture) =
                        self.stages[usize::from(stage)].filter(|t| textures.is_ready(*t))
                    {
                        let words = [
                            records.0,
                            records.1,
                            first + at as u32 * CRACK.words(),
                            picture.index(),
                        ];
                        // SAFETY: the push constants are crack.vert's and the records
                        // they point at were written just above; the picture is of the
                        // table and has arrived.
                        unsafe {
                            pass.draw(
                                PipelineId::Crack.index(),
                                &model_push(words, fog, &view.view_projection),
                                6,
                                run as u32,
                            );
                        }
                    }
                    at += run;
                }
            }
        }
        let push = |first: u32| {
            let mut push = [0u8; MODEL_PUSH_BYTES + 8];
            push[..MODEL_PUSH_BYTES].copy_from_slice(&model_push(
                [records.0, records.1, first, 1],
                fog,
                &view.view_projection,
            ));
            push[MODEL_PUSH_BYTES..MODEL_PUSH_BYTES + 4].copy_from_slice(&size[0].to_ne_bytes());
            push[MODEL_PUSH_BYTES + 4..].copy_from_slice(&size[1].to_ne_bytes());
            push
        };
        if outline {
            let through = self.overlay.is_some_and(|o| o.through);
            // The Block Overlay's faces first, under the edges.
            let fill = self.overlay.and_then(|o| o.fill).map(abgr);
            let count = self.boxes.len().min(room(frame_data, OUTLINE_BOX.bytes()));
            if let Some(colour) = fill
                && let Some((first, bytes)) = frame_data
                    .alloc(count as u32 * OUTLINE_BOX.words(), 4)
                    .filter(|_| count > 0)
            {
                for (b, record) in self.boxes.iter().zip(bytes.as_chunks_mut::<28>().0) {
                    write_box(record, b, colour);
                }
                let pipeline = if through {
                    PipelineId::OutlineFillThrough
                } else {
                    PipelineId::OutlineFill
                };
                // The fill's push constants say how many boxes there are: its fragments
                // look at the others.
                let mut fill_push = push(first);
                // The top bit: each box alone (`outline_fill.frag`).
                let words = count as u32 | if self.fill_each_box { 1 << 31 } else { 0 };
                fill_push[12..16].copy_from_slice(&words.to_ne_bytes());
                // SAFETY: the push constants are outline_fill.vert's and .frag's (as
                // outline.vert's, the fourth word the count) and the records they point
                // at were written just above.
                unsafe { pass.draw(pipeline.index(), &fill_push, 36, count as u32) };
            }
            let styles = stroke_styles(self.width, self.high_contrast, self.overlay.as_ref());
            let strokes = self.lines.len() * styles.iter().flatten().count();
            let count = strokes.min(room(frame_data, LINE.bytes()));
            if let Some((first, bytes)) = frame_data
                .alloc(count as u32 * LINE.words(), 4)
                .filter(|_| count > 0)
            {
                let drawn = outline_strokes(&self.lines, styles);
                for ((line, width, colour), record) in drawn.zip(bytes.as_chunks_mut::<32>().0) {
                    write_line(record, line, width, colour);
                }
                let pipeline = if through {
                    PipelineId::OutlineThrough
                } else {
                    PipelineId::Outline
                };
                // SAFETY: the push constants are outline.vert's and the records they
                // point at were written just above.
                unsafe { pass.draw(pipeline.index(), &push(first), 6, count as u32) };
            }
        }
        if extra {
            let count = self.extra_lines.len().min(room(frame_data, LINE.bytes()));
            if let Some((first, bytes)) = frame_data
                .alloc(count as u32 * LINE.words(), 4)
                .filter(|_| count > 0)
            {
                for (line, record) in self.extra_lines.iter().zip(bytes.as_chunks_mut::<32>().0) {
                    write_line(record, &line.ends, line.width, line.abgr);
                }
                // SAFETY: the push constants are outline.vert's and the records they
                // point at were written just above; PipelineId::Outline is always depth-tested.
                unsafe { pass.draw(PipelineId::Outline.index(), &push(first), 6, count as u32) };
            }
        }
        if on_top {
            let count = self.on_top_lines.len().min(room(frame_data, LINE.bytes()));
            if let Some((first, bytes)) = frame_data
                .alloc(count as u32 * LINE.words(), 4)
                .filter(|_| count > 0)
            {
                for (line, record) in self.on_top_lines.iter().zip(bytes.as_chunks_mut::<32>().0) {
                    write_line(record, &line.ends, line.width, line.abgr);
                }
                // SAFETY: as the extra lines'; PipelineId::OutlineThrough ignores the
                // depth, so these lie over everything drawn before them.
                unsafe {
                    pass.draw(
                        PipelineId::OutlineThrough.index(),
                        &push(first),
                        6,
                        count as u32,
                    )
                };
            }
        }
        if let Some((lines, seen)) = crosshair
            && room(frame_data, LINE.bytes()) >= lines.len()
            && let Some((first, bytes)) = frame_data.alloc(lines.len() as u32 * LINE.words(), 4)
        {
            for (line, record) in lines.iter().zip(bytes.as_chunks_mut::<32>().0) {
                write_line(record, &line.ends, line.width, line.abgr);
            }
            // Without fog (`FogMode.NONE`), depth-tested and written: the coloured
            // axes come after the black ones at the same depth, which the test keeps. As
            // the hands are: in their view, over the world's depths and against theirs.
            pass.set_depth_range(0.5, 0.75);
            let mut push = [0u8; MODEL_PUSH_BYTES + 8];
            push[..MODEL_PUSH_BYTES].copy_from_slice(&model_push(
                [records.0, records.1, first, 1],
                &Fog::NONE,
                &seen,
            ));
            push[MODEL_PUSH_BYTES..MODEL_PUSH_BYTES + 4].copy_from_slice(&size[0].to_ne_bytes());
            push[MODEL_PUSH_BYTES + 4..].copy_from_slice(&size[1].to_ne_bytes());
            // SAFETY: the push constants are outline.vert's and the records they point
            // at were written just above.
            unsafe { pass.draw(PipelineId::Outline.index(), &push, 6, lines.len() as u32) };
        }
    }
}

/// The parts of a state's model at a place, as the mesher picks them.
fn parts_of<'a>(table: &'a BlockTable, state: u32, pos: [i32; 3], out: &mut Vec<&'a ModelPart>) {
    out.clear();
    let s = table.state(state).seed_offset;
    table.models.parts(
        state,
        seed(
            pos[0] + i32::from(s[0]),
            pos[1] + i32::from(s[1]),
            pos[2] + i32::from(s[2]),
        ),
        out,
    );
}

/// Whether a model has anything that is seen through (`hasMaterialFlag` of the
/// translucent flag), using each part's precomputed flag in O(parts).
fn is_translucent(parts: &[&ModelPart]) -> bool {
    parts.iter().any(|p| p.translucent)
}

/// The record of a quad of cracks: its corners from the camera's block, each where the
/// terrain's own vertex is, and where the picture is read at each. `base` is the block's
/// place in its section and `origin` the section's corner from the camera's block.
/// `None` for a quad the terrain cannot hold either.
fn crack_words(quad: &BakedQuad, base: [f32; 3], origin: [f32; 3]) -> Option<[f32; 20]> {
    let mut words = [0.0; 20];
    for (n, p) in quad.positions().iter().enumerate() {
        for a in 0..3 {
            let in_section = position_of(position_code(base[a] + p[a])?);
            words[n * 3 + a] = in_section + origin[a];
        }
        let uv = crack_uv(quad.direction, *p);
        words[12 + n * 2] = uv[0];
        words[13 + n * 2] = uv[1];
    }
    Some(words)
}

/// The model's pose is relative to the camera. Its decal is projected from the block's origin.
fn model_crack(
    face: &ModelFace,
    transform: Affine,
    origin: [f32; 3],
    camera_offset: [f32; 3],
) -> [f32; 20] {
    let normal = transform.0.map(|[x, y, z, _]| {
        f64::from(x * face.normal[0] + y * face.normal[1] + z * face.normal[2])
    });
    let direction = ruthenium_sim::direction::Direction::approximate_nearest(normal).id();
    let mut words = [0.0; 20];
    for (i, [x, y, z, _, _]) in face.corners.into_iter().enumerate() {
        let point = transform.point([x / 16.0, y / 16.0, z / 16.0]);
        let local = std::array::from_fn(|a| point[a] - origin[a]);
        for a in 0..3 {
            words[3 * i + a] = point[a] - camera_offset[a];
        }
        words[12 + 2 * i..14 + 2 * i].copy_from_slice(&crack_uv(direction, local));
    }
    words
}

/// A box's record: its two corners and its faces' colour (red in the low byte).
fn write_box(bytes: &mut [u8; 28], [low, high]: &[[f32; 3]; 2], colour: u32) {
    let mut put = |word: u32, value: [u8; 4]| {
        let at = word as usize * 4;
        bytes[at..at + 4].copy_from_slice(&value);
    };
    for i in 0..3 {
        put(OUTLINE_BOX.offset("min") + i, low[i as usize].to_ne_bytes());
        put(
            OUTLINE_BOX.offset("max") + i,
            high[i as usize].to_ne_bytes(),
        );
    }
    put(OUTLINE_BOX.offset("colour"), colour.to_ne_bytes());
}

/// A line's record.
fn write_line(bytes: &mut [u8; 32], [from, to]: &[[f32; 3]; 2], width: f32, colour: u32) {
    let mut put = |word: u32, value: [u8; 4]| {
        let at = word as usize * 4;
        bytes[at..at + 4].copy_from_slice(&value);
    };
    for i in 0..3 {
        put(LINE.offset("from") + i, from[i as usize].to_ne_bytes());
        put(LINE.offset("to") + i, to[i as usize].to_ne_bytes());
    }
    put(LINE.offset("width"), width.to_ne_bytes());
    put(LINE.offset("colour"), colour.to_ne_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_two_and_a_half_pixels_wide_and_wider_on_wide_targets() {
        assert_eq!(line_width(854.0), 2.5);
        assert_eq!(line_width(1920.0), 2.5);
        assert_eq!(line_width(3840.0), 5.0);
    }

    /// On a sheet of the stages a quad reads its stage's tenth, from wherever its own
    /// coordinates lie.
    #[test]
    fn a_quad_of_cracks_is_moved_to_its_stage_of_the_sheet() {
        let quad = |v: [f32; 4]| {
            let mut words = [0.0; 20];
            for (n, v) in v.into_iter().enumerate() {
                words[12 + n * 2] = 0.25;
                words[13 + n * 2] = v;
            }
            words
        };
        let moved = |v: [f32; 4], stage| {
            let mut words = quad(v);
            sheet_v(&mut words, stage);
            assert!((0..4).all(|n| words[12 + n * 2] == 0.25), "u stays");
            [words[13], words[15], words[17], words[19]]
        };
        assert_eq!(
            moved([0.25, 0.25, 0.75, 0.75], 0),
            [0.025, 0.025, 0.075, 0.075]
        );
        // A side's `v` is `-y`: from -1 to 0, read as from 0 to (nearly) 1.
        let last = (3.0 + (1.0 - 1.0 / 1024.0)) / 10.0;
        assert_eq!(moved([-1.0, -1.0, 0.0, 0.0], 3), [0.3, 0.3, last, last]);
        assert_eq!(moved([-0.5, -0.5, 0.0, 0.0], 3), [0.35, 0.35, last, last]);
        // A hair under a whole number is that number.
        assert_eq!(moved([-1.0e-6, 0.5, 0.5, -1.0e-6], 9)[1], 0.95);
        assert_eq!(moved([-1.0e-6, 0.5, 0.5, -1.0e-6], 9)[0], 0.9);
        // Taller than a block: cut off, not into the next stage.
        assert_eq!(
            moved([0.0, 0.0, 1.5, 1.5], 1),
            [
                0.1,
                0.1,
                (1.0 + (1.0 - 1.0 / 1024.0)) / 10.0,
                (1.0 + (1.0 - 1.0 / 1024.0)) / 10.0
            ]
        );
    }

    #[test]
    fn crack_uvs_match_the_games_decal_generator() {
        // SheetedDecalTextureGenerator with an identity pose, unit scale, and
        // three distinct nonzero coordinates so swapped axes and sign errors show.
        let expected = [
            [0.12500006, -0.625],
            [0.12500006, 0.625],
            [-0.12500006, -0.375],
            [0.12500006, -0.375],
            [-0.625, -0.375],
            [0.625, -0.375],
        ];
        for (direction, uv) in expected.into_iter().enumerate() {
            let actual = crack_uv(direction as u8, [0.125, 0.375, 0.625]);
            for (value, want) in actual.into_iter().zip(uv) {
                assert!((value - want).abs() < 1e-6, "face {direction}: {actual:?}");
            }
        }
    }

    #[test]
    fn high_contrast_outlines_are_cyan_over_wide_black() {
        let lines = [[[0.0; 3], [1.0, 0.0, 0.0]], [[0.0; 3], [0.0, 1.0, 0.0]]];
        let plain: Vec<(f32, u32)> = outline_strokes(&lines, stroke_styles(2.5, false, None))
            .map(|s| (s.1, s.2))
            .collect();
        assert_eq!(plain, [(2.5, 102 << 24); 2]);
        let strokes: Vec<(usize, f32, u32)> =
            outline_strokes(&lines, stroke_styles(2.5, true, None))
                .map(|(l, w, c)| (lines.iter().position(|x| x == l).unwrap(), w, c))
                .collect();
        // Black under first, then the cyan of vanilla's -11010079 (0xFF57FFE1 ARGB).
        assert_eq!(
            strokes,
            [
                (0, 7.0, 0xFF00_0000),
                (1, 7.0, 0xFF00_0000),
                (0, 2.5, 0xFFE1_FF57),
                (1, 2.5, 0xFFE1_FF57)
            ]
        );
        assert_eq!(-11010079i32 as u32, 0xFF57_FFE1);
    }

    #[test]
    fn the_debug_crosshair_is_the_worlds_axes_a_block_ahead() {
        let forward = [0.0, -0.6, 0.8];
        let lines = debug_crosshair_lines(forward, 3);
        let s = 0.03;
        // Black and 4 pixels wide first, then east red, up green, south light blue at 2.
        let drawn: Vec<([f32; 3], f32, u32)> = lines
            .iter()
            .map(|l| {
                assert_eq!(l.ends[0], forward);
                (
                    std::array::from_fn(|i| l.ends[1][i] - forward[i]),
                    l.width,
                    l.abgr,
                )
            })
            .collect();
        let d = |i: usize| -> [f32; 3] {
            let mut v = [0.0; 3];
            v[i] = s;
            std::array::from_fn(|k| (forward[k] + v[k]) - forward[k])
        };
        assert_eq!(
            drawn,
            [
                (d(0), 4.0, 0xFF00_0000),
                (d(1), 4.0, 0xFF00_0000),
                (d(2), 4.0, 0xFF00_0000),
                (d(0), 2.0, 0xFF00_00FF),
                (d(1), 2.0, 0xFF00_FF00),
                (d(2), 2.0, 0xFFFF_7F7F),
            ]
        );
        // Vanilla's colours as ints: -65536, -16711936, -8421377.
        assert_eq!(-8421377i32 as u32, 0xFF7F_7FFF);
        // Drawn last only, only while set, and in the view it is given.
        let hand = View::new(
            &crate::terrain::CameraPose {
                position: [0.5, 70.0, 0.5],
                y_rot: 0.0,
                x_rot: 36.87,
                fov: 70.0,
            },
            1.5,
        );
        let mut marks = BlockMarks::new([None; STAGES]);
        assert!(marks.debug_crosshair.is_none());
        marks.debug_crosshair_set(Some((forward, 2, &hand)));
        let (lines, seen) = marks.debug_crosshair.unwrap();
        assert_eq!(lines[0].ends[1][0], 0.02);
        assert_eq!(seen, hand.view_projection);
        // Its middle is the screen's.
        let ahead = [
            0.0,
            -(36.87f32.to_radians().sin()),
            36.87f32.to_radians().cos(),
        ];
        for row in 0..2 {
            let at: f32 = (0..3).map(|c| seen[c * 4 + row] * ahead[c]).sum();
            assert!((at + seen[12 + row]).abs() < 1e-5);
        }
        assert_eq!(marks.plan(When::Last), (None, false, false));
        marks.debug_crosshair_set(None);
        assert!(marks.debug_crosshair.is_none());
    }

    #[test]
    fn the_overlay_takes_the_outlines_place() {
        let lines = [[[0.0; 3], [1.0, 0.0, 0.0]], [[0.0; 3], [0.0, 1.0, 0.0]]];
        let overlay = BlockOverlay {
            outline: Some(0x80FF_A05A),
            width: 2.0,
            fill: Some(0x33FF_FFFF),
            through: false,
        };
        // In its colour (red in the low byte), as wide as it says, once.
        let strokes = |high_contrast, o: &BlockOverlay| -> Vec<(f32, u32)> {
            outline_strokes(&lines, stroke_styles(2.5, high_contrast, Some(o)))
                .map(|s| (s.1, s.2))
                .collect()
        };
        assert_eq!(strokes(false, &overlay), [(5.0, 0x805A_A0FF); 2]);
        // With High Contrast, over its black, as much wider as the module's edges are.
        assert_eq!(
            strokes(true, &overlay),
            [
                (14.0, 0xFF00_0000),
                (14.0, 0xFF00_0000),
                (5.0, 0x805A_A0FF),
                (5.0, 0x805A_A0FF)
            ]
        );
        let bare = BlockOverlay {
            outline: None,
            ..overlay
        };
        assert!(strokes(false, &bare).is_empty());
        assert!(strokes(true, &bare).is_empty());
        // Over what is in front of it, it comes after the terrain seen through.
        let mut marks = BlockMarks::new([None; STAGES]);
        assert!(!marks.outline_late());
        marks.set_overlay(Some(overlay));
        assert!(!marks.outline_late());
        marks.set_overlay(Some(BlockOverlay {
            through: true,
            ..overlay
        }));
        assert!(marks.outline_late());
        marks.set_overlay(None);
        marks.outline_translucent = true;
        assert!(marks.outline_late());
    }

    #[test]
    fn a_box_is_written_where_the_shader_reads_it() {
        let mut bytes = [0u8; 28];
        write_box(
            &mut bytes,
            &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]],
            abgr(0x33FF_8000),
        );
        let word = |i: usize| f32::from_ne_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([word(0), word(1), word(2)], [1.0, 2.0, 3.0]);
        assert_eq!([word(4), word(5), word(6)], [4.0, 5.0, 6.0]);
        assert_eq!(bytes[12..16], [0xFF, 0x80, 0x00, 0x33]);
        assert_eq!(OUTLINE_BOX.bytes(), 28);
    }

    #[test]
    fn a_line_is_written_where_the_shader_reads_it() {
        let mut bytes = [0u8; 32];
        write_line(
            &mut bytes,
            &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]],
            2.5,
            OUTLINE,
        );
        let word = |i: usize| f32::from_ne_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([word(0), word(1), word(2), word(3)], [1.0, 2.0, 3.0, 2.5]);
        assert_eq!([word(4), word(5), word(6)], [4.0, 5.0, 6.0]);
        assert_eq!(bytes[28..], [0, 0, 0, 102]);
        assert_eq!((LINE.bytes(), CRACK.bytes()), (32, 80));
    }

    #[test]
    fn a_turned_model_projects_from_its_block_on_the_turned_face() {
        let face = ModelFace {
            normal: [1.0, 0.0, 0.0],
            corners: [[4.0, 8.0, 12.0, 0.0, 0.0]; 4],
        };
        let origin = [10.5, 1.0, -3.0];
        let model = Affine::IDENTITY
            .translate(origin)
            .rotate_y(std::f32::consts::FRAC_PI_2);
        let words = model_crack(&face, model, origin, [-0.5, 0.0, 0.0]);
        assert_eq!(&words[..3], &[11.75, 1.5, -3.25]);
        assert_eq!(&words[12..14], &[-0.75, -0.5]);
    }

    #[test]
    fn a_crack_is_where_the_terrains_vertex_is() {
        let make_quad = |positions: [[f32; 3]; 4]| {
            BakedQuad::new(
                positions,
                [[0.0; 2]; 4],
                1,
                -1,
                None,
                0,
                Layer::Solid,
                false,
                None,
            )
        };
        let mut pos = [
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [1.0, 1.0, 0.0],
        ];
        let quad = make_quad(pos);
        // The block at 3, 5, 15 of a section whose corner is 16 blocks west of the
        // camera's block.
        let words = crack_words(&quad, [3.0, 5.0, 15.0], [-16.0, 0.0, 32.0]).unwrap();
        assert_eq!(words[..3], [-13.0, 6.0, 47.0]);
        assert_eq!(words[6..9], [-12.0, 6.0, 48.0]);
        // The picture's corners are the face's.
        assert_eq!(words[12..], [0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0]);
        // A corner that is no whole 2048th of a block is where the terrain rounds it to.
        pos[0] = [0.1, 0.9, 0.3];
        let slanted = make_quad(pos);
        let words = crack_words(&slanted, [0.0; 3], [0.0; 3]).unwrap();
        assert_eq!(words[0], (0.1f32 * 2048.0).round() / 2048.0);
        // Beyond what a section's vertices reach there is nothing.
        pos[0] = [40.0, 0.0, 0.0];
        let slanted = make_quad(pos);
        assert!(crack_words(&slanted, [0.0; 3], [0.0; 3]).is_none());
    }

    #[test]
    fn chunk_borders_add_to_the_extra_lines_and_draw_their_box_after_translucent() {
        let mut marks = BlockMarks::new([None; STAGES]);
        let line = |w| crate::hitboxes::ExtraLine {
            ends: [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0]],
            width: w,
            abgr: 0xFFFF_FFFF,
        };
        marks.set_extra_lines(|out| out.push(line(1.0)));
        marks.chunk_borders_set(|lines, on_top| {
            lines.push(line(2.0));
            on_top.push(line(3.0));
        });
        assert_eq!(marks.extra_lines, [line(1.0), line(2.0)]);
        assert_eq!(marks.on_top_lines, [line(3.0)]);
        assert!(!marks.chunk_borders_on_top_at(When::Solid));
        assert!(!marks.chunk_borders_on_top_at(When::BeforeTranslucent));
        assert!(marks.chunk_borders_on_top_at(When::AfterTranslucent));
        // Off the next frame, and nothing drawn when nothing is.
        marks.chunk_borders_set(|_, _| {});
        assert!(!marks.chunk_borders_on_top_at(When::AfterTranslucent));
        marks.chunk_borders_set(|_, on_top| on_top.push(line(3.0)));
        marks.gather_nothing();
        assert!(marks.on_top_lines.is_empty());
    }

    #[test]
    fn extra_lines_are_stored_cleared_and_scheduled_only_before_translucent() {
        let mut marks = BlockMarks::new([None; STAGES]);
        assert!(marks.extra_lines.is_empty());
        assert_eq!(marks.plan(When::Solid), (None, false, false));
        assert_eq!(marks.plan(When::BeforeTranslucent), (None, false, false));
        assert_eq!(marks.plan(When::AfterTranslucent), (None, false, false));

        // Vanilla block outline works unchanged when extra_lines is empty.
        marks.lines.push([[0.0; 3], [1.0, 0.0, 0.0]]);
        assert_eq!(marks.plan(When::BeforeTranslucent), (None, true, false));
        marks.lines.clear();

        // Adding extra lines schedules BeforeTranslucent even with no targeted block.
        let line = crate::hitboxes::ExtraLine {
            ends: [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0]],
            width: 2.5,
            abgr: 0xFFFF_FFFF,
        };
        marks.set_extra_lines(|out| out.push(line));
        assert_eq!(marks.extra_lines, [line]);
        assert_eq!(marks.plan(When::Solid), (None, false, false));
        assert_eq!(marks.plan(When::BeforeTranslucent), (None, false, true));
        assert_eq!(marks.plan(When::AfterTranslucent), (None, false, false));

        // Even with a "through" block overlay, extra lines stay in BeforeTranslucent.
        marks.set_overlay(Some(BlockOverlay {
            outline: Some(0xFFFF_FFFF),
            width: 1.0,
            fill: None,
            through: true,
        }));
        marks.lines.push([[0.0; 3], [1.0, 0.0, 0.0]]);
        assert_eq!(marks.plan(When::BeforeTranslucent), (None, false, true));
        assert_eq!(marks.plan(When::AfterTranslucent), (None, true, false));

        // Replacing extra lines clears previous ones; gather_nothing clears all of them.
        marks.set_extra_lines(|_| {});
        assert!(marks.extra_lines.is_empty());
        marks.extra_lines_mut().push(line);
        assert_eq!(marks.extra_lines.len(), 1);
        marks.gather_nothing();
        assert!(marks.extra_lines.is_empty());
        assert_eq!(marks.plan(When::BeforeTranslucent), (None, false, false));
    }
}
