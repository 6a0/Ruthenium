//! Text for the modern menus: Nunito (bundled, SIL OFL 1.1), shaped with harfrust (kerning
//! and the font's default features), drawn from a multi-channel signed distance field
//! (MSDF) atlas built with fdsm, so one atlas renders crisp text at any size.
//!
//! Each weight is a static instance of Nunito with overlaps removed (distance fields need
//! that; see `fonts/README.md`); each has its own atlas entries. A system font's overlaps
//! are cut away as its glyphs' fields are made ([`overlap`]).
//!
//! Characters Nunito lacks come from fonts already on the system ([`fallback`]), and
//! after them from the game's own GNU Unifont ([`unifont`]). A word that needs a system
//! font is set wholly in it where it can be, so a word in small capitals does not mix two
//! typefaces; Unifont only ever takes the characters no other font has. The atlas starts
//! with what the menus' own text needs and takes in
//! the glyphs of other text (server names and messages, typed text) as it is drawn:
//! [`TextList`] notes the glyphs it had to leave out, and they are rendered and added.
//!
//! Obfuscated text (`§k`) is set as the text itself, so its line never moves, and each of
//! its glyphs is drawn, a frame at a time, as another of about its advance from its own
//! font ([`Fonts::obf_shape`], [`ObfGlyph`]), as vanilla's `Font.getGlyph` swaps in
//! `FontSet.getRandomGlyph`'s pick of the same rounded-up advance.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use fdsm::bezier::scanline::FillRule;
use fdsm::bezier::{Point, Segment};
use fdsm::correct_error::{ErrorCorrectionConfig, correct_error_msdf};
use fdsm::generate::generate_msdf;
use fdsm::render::correct_sign_msdf;
use fdsm::shape::Shape;
use fdsm::transform::Transform;
use harfrust::font::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use harfrust::{Buffer, Font as Face, GlyphId, ShapeOptions, ShaperFont};
use image::Rgb32FImage;
use rayon::prelude::*;

pub mod fallback;
pub mod overlap;
mod unifont;

use fallback::{Chain, SystemFonts, has_outline};
use fdsm::shape::Contour;

/// The bundled fonts, by weight (`fonts/README.md`).
const FONTS: [(Weight, &[u8]); 4] = [
    (
        Weight::REGULAR,
        include_bytes!("../fonts/Nunito-Regular.ttf"),
    ),
    (Weight::MEDIUM, include_bytes!("../fonts/Nunito-Medium.ttf")),
    (
        Weight::SEMIBOLD,
        include_bytes!("../fonts/Nunito-SemiBold.ttf"),
    ),
    (
        Weight::EXTRABOLD,
        include_bytes!("../fonts/Nunito-ExtraBold.ttf"),
    ),
];

/// Atlas texels per em.
const EM_TEXELS: f64 = 48.0;
/// Distance range of the field in atlas texels: 0..1 in the texture spans -3..+3 texels.
const RANGE: f64 = 6.0;
/// Texels kept around each glyph's outline (at least half the range, plus filtering).
const PAD: f64 = 4.0;
/// Atlas side in texels at first.
pub const ATLAS_SIZE: u32 = 1024;
/// The largest the atlas grows to as it takes in glyphs.
pub const MAX_ATLAS_SIZE: u32 = 2048;

/// A font weight (100 to 900). Only the bundled weights exist; others use the nearest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Weight(pub u16);

impl Weight {
    pub const REGULAR: Weight = Weight(400);
    pub const MEDIUM: Weight = Weight(500);
    pub const SEMIBOLD: Weight = Weight(600);
    pub const EXTRABOLD: Weight = Weight(800);
}

/// Which font a glyph is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FaceId {
    /// Nunito at this weight (the nearest bundled one draws it).
    Nunito(Weight),
    /// A system font, by its file's place in the fallback list.
    System(u16),
    /// The game's Unifont: the plane of the character, whose place in it is the glyph id,
    /// and whether it is drawn bold (vanilla's second copy a pixel to the right).
    Unifont { plane: u8, bold: bool },
}

/// One glyph of a shaped line: its font, its id there, and its pen position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    pub face: FaceId,
    pub id: u16,
    pub x: f32,
    pub y: f32,
}

impl Glyph {
    /// The glyph's atlas key.
    pub fn key(&self) -> (FaceId, u16) {
        (self.face, self.id)
    }
}

/// The menus' typeface at a set of weights, and the fallback fonts behind it.
pub struct Fonts {
    faces: Vec<(Weight, Face)>,
    fallback: Fallback,
    /// Obfuscated text's stand-ins, by font (made the first time a font's are needed).
    obf_pools: Mutex<HashMap<FaceId, Arc<ObfPool>>>,
    /// The lines [`Fonts::shape_kept`] has shaped.
    kept: Mutex<KeptLines>,
}

/// Lines of a [`Fonts`], by [`line_hash`], and the fallback fonts they were shaped with
/// ([`fallback::revision`] and the mode: a line may have other glyphs with others).
#[derive(Default)]
struct KeptLines {
    with: (u32, u8),
    lines: HashMap<u64, KeptLine>,
}

/// A line with the words and the style it is of.
struct KeptLine {
    words: Box<str>,
    style: (u32, u16, u32),
    line: Arc<Line>,
}

/// So many lines are kept at most: one more, and all are forgotten (those still wanted
/// are shaped again as they are asked for; words that change with every frame would
/// otherwise be kept for ever).
const KEPT_LINES: usize = 8192;

/// Where the characters Nunito lacks come from.
#[derive(Clone, Copy)]
enum Fallback {
    None,
    /// The process's: the system's fonts (found the first time a character needs them)
    /// and Unifont (once it has come), as [`fallback::set_mode`] says.
    System,
    Given(Chain),
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let w: Vec<u16> = self.faces.iter().map(|(w, _)| w.0).collect();
        f.debug_struct("Fonts").field("weights", &w).finish()
    }
}

/// How a run of text looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// Em size in pixels.
    pub size: f32,
    pub weight: Weight,
    /// Extra space after each glyph but the last, in ems.
    pub tracking: f32,
}

/// A shaped line: glyphs and their pen positions in pixels from the line's origin (the
/// baseline's left end).
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub size: f32,
    pub glyphs: Vec<Glyph>,
    /// Advance width in pixels.
    pub width: f32,
    /// The glyphs drawn obfuscated, in the order of `glyphs` (none but for
    /// [`Fonts::obf_shape`]).
    pub obf: Vec<ObfGlyph>,
}

/// Lines shaped in a frame, kept for the next: text drawn every frame, as the HUD's
/// readouts are, is shaped when it or its style changes and not again each frame. A line
/// is forgotten once a frame has gone by without it, and every line when a fallback font
/// arrives ([`fallback::revision`]: the line may have a glyph now that it lacked). The
/// lines are those of one [`Fonts`].
#[derive(Debug, Default)]
pub struct LineCache {
    /// Cached lines by FNV-1a hash of their text and style, stamped with the last frame
    /// that read them so hits are a single lookup + integer write (no map removal/insert).
    entries: RefCell<HashMap<u64, Kept>>,
    frame: Cell<u64>,
    revision: Cell<u32>,
}

/// A line kept, with what it was shaped from: its style as bits (size, weight, tracking).
#[derive(Debug)]
struct Kept {
    text: Box<str>,
    style: (u32, u16, u32),
    line: Arc<Line>,
    last_frame: u64,
}

#[inline]
fn line_hash(text: &str, style: (u32, u16, u32)) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in text.as_bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    let s = (u64::from(style.0) << 32) | (u64::from(style.1) << 16) ^ u64::from(style.2);
    h = (h ^ s).wrapping_mul(0x0000_0100_0000_01b3);
    h ^ (h >> 33)
}

impl LineCache {
    pub fn new() -> LineCache {
        LineCache::default()
    }

    /// `text` as [`Fonts::shape`] shapes it in `style`: shaped now only if it was not in
    /// this frame or the last.
    pub fn shape(&self, fonts: &Fonts, text: &str, style: TextStyle) -> Arc<Line> {
        let mut entries = self.entries.borrow_mut();
        let revision = fallback::revision();
        if self.revision.replace(revision) != revision {
            entries.clear();
        }
        let style_bits = (
            style.size.to_bits(),
            style.weight.0,
            style.tracking.to_bits(),
        );
        let hash = line_hash(text, style_bits);
        let frame = self.frame.get();
        // (Two lines of one hash take each other's place: shaped again, never mixed up.)
        if let Some(k) = entries.get_mut(&hash)
            && *k.text == *text
            && k.style == style_bits
        {
            k.last_frame = frame;
            return k.line.clone();
        }
        let line = Arc::new(fonts.shape(text, style));
        entries.insert(
            hash,
            Kept {
                text: text.into(),
                style: style_bits,
                line: line.clone(),
                last_frame: frame,
            },
        );
        line
    }

    /// The frame is over: the lines it did not ask for are forgotten.
    pub fn end_frame(&self) {
        let frame = self.frame.get();
        let mut entries = self.entries.borrow_mut();
        if !entries.is_empty() {
            entries.retain(|_, k| k.last_frame == frame);
        }
        self.frame.set(frame.wrapping_add(1));
    }

    /// How many lines are kept.
    pub fn len(&self) -> usize {
        self.entries.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Fonts {
    /// The typeface at each of `weights` (each the nearest bundled weight, under the asked
    /// one), with the system's fonts for what it lacks (unless they are turned off).
    pub fn new(weights: &[Weight]) -> Fonts {
        Fonts {
            fallback: Fallback::System,
            ..Fonts::nunito(weights)
        }
    }

    /// Like [`Fonts::new`], with these fallback fonts instead of the system's.
    pub fn with_fallback(weights: &[Weight], fallback: &'static SystemFonts) -> Fonts {
        Fonts::with_chain(
            weights,
            Chain {
                system: Some(fallback),
                unifont: None,
            },
        )
    }

    /// Like [`Fonts::new`], with these fallback fonts instead of the process's.
    pub fn with_chain(weights: &[Weight], chain: Chain) -> Fonts {
        Fonts {
            fallback: Fallback::Given(chain),
            ..Fonts::nunito(weights)
        }
    }

    /// Nunito alone.
    pub fn nunito(weights: &[Weight]) -> Fonts {
        let faces = weights
            .iter()
            .map(|&w| {
                let (_, bytes) = FONTS
                    .iter()
                    .min_by_key(|(b, _)| b.0.abs_diff(w.0))
                    .expect("bundled fonts");
                (w, Face::new(*bytes, 0).expect("the bundled font parses"))
            })
            .collect();
        Fonts {
            faces,
            fallback: Fallback::None,
            obf_pools: Mutex::new(HashMap::new()),
            kept: Mutex::new(KeptLines::default()),
        }
    }

    /// The face for `weight`, or the nearest one loaded.
    fn face(&self, weight: Weight) -> &Face {
        &self
            .faces
            .iter()
            .min_by_key(|(w, _)| w.0.abs_diff(weight.0))
            .expect("at least one weight")
            .1
    }

    /// The fallback fonts, if there are any.
    fn fallback(&self) -> Option<Chain> {
        match self.fallback {
            Fallback::None => None,
            Fallback::System => Chain::current(),
            Fallback::Given(c) => Some(c),
        }
    }

    /// The face a glyph of `id` comes from (none for Unifont's, which have no face).
    fn face_of(&self, id: FaceId) -> Option<&Face> {
        match id {
            FaceId::Nunito(w) => Some(self.face(w)),
            FaceId::System(file) => self.fallback()?.system?.face(file),
            FaceId::Unifont { .. } => None,
        }
    }

    /// The outline of a glyph, in its font's units, its box (`x_min, y_min, x_max, y_max`)
    /// and the units to the em.
    fn outline(
        &self,
        (id, glyph): (FaceId, u16),
    ) -> Option<(fdsm::shape::Shape<Contour>, [f64; 4], f64)> {
        if let FaceId::Unifont { plane, bold } = id {
            let c = unifont::char_of(plane, glyph)?;
            let (shape, bbox) = unifont::outline(self.fallback()?.unifont?, c, bold)?;
            return Some((shape, bbox, unifont::ROWS_PER_EM));
        }
        let face = self.face_of(id)?;
        let mut pen = Outline::default();
        draw(face, glyph, &mut pen)?;
        Some((pen.shape, pen.bounds.0?, f64::from(face.units_per_em())))
    }

    /// A glyph's box (`x_min, y_min, x_max, y_max`, its font's units, y up) and the
    /// units to the em; none for a glyph without ink.
    fn glyph_box(&self, (id, glyph): (FaceId, u16)) -> Option<([f64; 4], f64)> {
        if let FaceId::Unifont { plane, bold } = id {
            let c = unifont::char_of(plane, glyph)?;
            let (_, bbox) = unifont::outline(self.fallback()?.unifont?, c, bold)?;
            return Some((bbox, unifont::ROWS_PER_EM));
        }
        let face = self.face_of(id)?;
        let mut bounds = Bounds::default();
        draw(face, glyph, &mut bounds)?;
        Some((bounds.0?, f64::from(face.units_per_em())))
    }

    /// The box round a shaped line's ink (`x_min, y_min, x_max, y_max`), in pixels from
    /// its origin with y down; none for a line without ink.
    pub fn ink(&self, line: &Line) -> Option<[f32; 4]> {
        line.glyphs
            .iter()
            .filter_map(|g| {
                let (b, em) = self.glyph_box(g.key())?;
                let k = (f64::from(line.size) / em) as f32;
                let b = b.map(|v| v as f32 * k);
                Some([g.x + b[0], g.y - b[3], g.x + b[2], g.y - b[1]])
            })
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
    }

    pub fn weights(&self) -> impl Iterator<Item = Weight> + '_ {
        self.faces.iter().map(|(w, _)| *w)
    }

    /// Capital height in ems (for centring text on a line).
    pub fn cap_height(&self, weight: Weight) -> f32 {
        let f = self.face(weight);
        f.metrics()
            .cap_height
            .map_or(0.7, |cap| cap.to_f32() / f32::from(f.units_per_em()))
    }

    /// Shapes one line of text: in runs of one font each, set end to end.
    pub fn shape(&self, text: &str, style: TextStyle) -> Line {
        let mut glyphs = Vec::with_capacity(text.len());
        let width = self.shape_each(text, style, |g, _, _| glyphs.push(g));
        Line {
            size: style.size,
            glyphs,
            width,
            obf: Vec::new(),
        }
    }

    /// [`Fonts::shape`], or the line it shaped the last time it was asked for these words
    /// in this style: for a screen's labels, which are the same every time it is laid
    /// out and often the same as each other (a settings screen shapes the words of
    /// every step of every slider, thousands of them, each time it opens).
    pub fn shape_kept(&self, text: &str, style: TextStyle) -> Arc<Line> {
        let style_bits = (
            style.size.to_bits(),
            style.weight.0,
            style.tracking.to_bits(),
        );
        let hash = line_hash(text, style_bits);
        let with = (fallback::revision(), fallback::mode() as u8);
        {
            let mut kept = self.kept.lock().expect("kept lines lock");
            if kept.with != with {
                kept.with = with;
                kept.lines.clear();
            }
            // (Two lines of one hash take each other's place: shaped again, never mixed up.)
            if let Some(k) = kept.lines.get(&hash)
                && *k.words == *text
                && k.style == style_bits
            {
                return k.line.clone();
            }
        }
        let line = Arc::new(self.shape(text, style));
        let mut kept = self.kept.lock().expect("kept lines lock");
        if kept.with == with {
            if kept.lines.len() >= KEPT_LINES {
                kept.lines.clear();
            }
            let k = KeptLine {
                words: text.into(),
                style: style_bits,
                line: line.clone(),
            };
            kept.lines.insert(hash, k);
        }
        line
    }

    /// Shapes `text` as [`Fonts::shape`] does, all of it obfuscated (`§k`): each glyph
    /// but a space's is noted with its stand-ins, from which [`TextList`] draws one a
    /// frame. The line is set, and measures, as the text itself (vanilla measures and
    /// lines up obfuscated text by its own characters' advances, `StringSplitter`).
    pub fn obf_shape(&self, text: &str, style: TextStyle) -> Line {
        let mut glyphs = Vec::with_capacity(text.len());
        let mut obf = Vec::new();
        let mut pool: Option<Arc<ObfPool>> = None;
        let em = if style.size > 0.0 { style.size } else { 1.0 };
        let width = self.shape_each(text, style, |g, at, advance| {
            // Vanilla leaves spaces be (`Font.getGlyph`, codepoint 32); so do we any
            // whitespace, which has nothing to draw.
            let space = text.get(at..).and_then(|s| s.chars().next());
            if !space.is_some_and(char::is_whitespace) {
                let family = obf_family(g.face);
                let p = match &pool {
                    Some(p) if p.family == family => p.clone(),
                    _ => pool.insert(self.obf_pool(family)).clone(),
                };
                let (start, len) = p.near(advance / em);
                obf.push(ObfGlyph {
                    index: glyphs.len() as u32,
                    advance,
                    pool: p,
                    start,
                    len,
                });
            }
            glyphs.push(g);
        });
        Line {
            size: style.size,
            glyphs,
            width,
            obf,
        }
    }

    /// Each character's advance in pixels as [`Fonts::shape`] sets `text`, added to
    /// `out`: its glyphs' advances with the tracking before them. A character drawn as
    /// part of another's glyph (a mark set with its letter) or not at all has none, so
    /// they add up to the line's width. A word is measured as the font it is set in
    /// sets it, kerning and all, not its characters each on their own.
    pub fn measure_advances(&self, text: &str, style: TextStyle, out: &mut Vec<f32>) {
        let track = style.tracking * style.size;
        let mut by_byte = vec![0.0f32; text.len()];
        let mut first = true;
        self.shape_each(text, style, |_, at, advance| {
            if let Some(a) = by_byte.get_mut(at) {
                *a += advance + if first { 0.0 } else { track };
            }
            first = false;
        });
        out.extend(text.char_indices().map(|(i, _)| by_byte[i]));
    }

    /// Shapes `text` (see [`Fonts::shape`]), handing each glyph to `each` with the byte
    /// offset of the character its cluster begins at and its advance in pixels (without
    /// the tracking before it); returns the line's width.
    fn shape_each(
        &self,
        text: &str,
        style: TextStyle,
        mut each: impl FnMut(Glyph, usize, f32),
    ) -> f32 {
        let track = style.tracking * style.size;
        let mut x = 0.0f32;
        let mut first = true;
        for (range, id) in self.runs(text, style.weight) {
            if let FaceId::Unifont { bold, .. } = id {
                let Some(font) = self.fallback().and_then(|c| c.unifont) else {
                    continue;
                };
                // Pictures, not outlines to shape: each at vanilla's advance.
                for (i, c) in text[range.clone()].char_indices() {
                    if unifont::invisible(c) || !font.has(c) {
                        continue;
                    }
                    if !first {
                        x += track;
                    }
                    first = false;
                    let (plane, id) = unifont::key(c);
                    let advance = unifont::advance(font, c, bold) * style.size;
                    let glyph = Glyph {
                        face: FaceId::Unifont { plane, bold },
                        id,
                        x,
                        y: 0.0,
                    };
                    each(glyph, range.start + i, advance);
                    x += advance;
                }
                continue;
            }
            let Some(face) = self.face_of(id) else {
                continue;
            };
            let mut buffer = Buffer::new();
            buffer.push_str(&text[range.clone()]);
            // Nunito has no right-to-left script: its runs read left to right, whatever
            // stray character comes first. Other runs are guessed (a Hebrew word reads
            // right to left).
            if matches!(id, FaceId::Nunito(_)) {
                buffer.set_direction(harfrust::Direction::LeftToRight);
            }
            buffer.guess_segment_properties();
            if harfrust::shape(&ShaperFont::new(face), &mut buffer, ShapeOptions::new()).is_err() {
                continue;
            }
            let scale = style.size / f32::from(face.units_per_em());
            for (info, pos) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
                if !first {
                    x += track;
                }
                first = false;
                let advance = pos.x_advance as f32 * scale;
                let glyph = Glyph {
                    face: id,
                    id: info.glyph_id as u16,
                    x: x + pos.x_offset as f32 * scale,
                    y: -(pos.y_offset as f32) * scale,
                };
                each(glyph, range.start + info.cluster as usize, advance);
                x += advance;
            }
        }
        x
    }

    /// The stand-ins for obfuscated glyphs of `family` (an [`obf_family`]).
    fn obf_pool(&self, family: FaceId) -> Arc<ObfPool> {
        if let Some(p) = self
            .obf_pools
            .lock()
            .expect("obfuscation lock")
            .get(&family)
        {
            return p.clone();
        }
        let pool = Arc::new(self.obf_build(family));
        // A font that has not come yet (Unifont) gives none: ask again next time.
        if !pool.glyphs.is_empty() {
            self.obf_pools
                .lock()
                .expect("obfuscation lock")
                .insert(family, pool.clone());
        }
        pool
    }

    /// [`obf_chars`] in `family`, by advance.
    fn obf_build(&self, family: FaceId) -> ObfPool {
        let mut glyphs = Vec::new();
        if let FaceId::Unifont { bold, .. } = family {
            if let Some(font) = self.fallback().and_then(|c| c.unifont) {
                for c in obf_chars() {
                    if font.has(c) && !unifont::invisible(c) {
                        let (plane, id) = unifont::key(c);
                        glyphs.push(ObfCandidate {
                            advance: unifont::advance(font, c, bold),
                            face: FaceId::Unifont { plane, bold },
                            id,
                        });
                    }
                }
            }
        } else if let Some(face) = self.face_of(family) {
            let em = f32::from(face.units_per_em());
            for c in obf_chars() {
                let Some(g) = fallback::glyph_index(face, c) else {
                    continue;
                };
                if fallback::has_ink(face, g) {
                    glyphs.push(ObfCandidate {
                        advance: face.glyph_metrics().h_advance(g) / em,
                        face: family,
                        id: g.to_u32() as u16,
                    });
                }
            }
        }
        glyphs.sort_by(|a, b| a.advance.total_cmp(&b.advance).then(a.id.cmp(&b.id)));
        glyphs.dedup_by_key(|g| (g.face, g.id));
        ObfPool { family, glyphs }
    }

    /// `text` in runs of one font each (see [`itemize`]). Unifont's runs are in plane 0;
    /// [`Fonts::shape`] gives each glyph its own.
    fn runs(&self, text: &str, weight: Weight) -> Vec<(std::ops::Range<usize>, FaceId)> {
        let nunito = FaceId::Nunito(weight);
        let primary = self.face(weight);
        let all_nunito = || {
            text.chars()
                .all(|c| ignorable(c) || c.is_control() || has_outline(primary, c))
        };
        let fallback = match self.fallback {
            Fallback::None => None,
            // The system's fonts are only looked for once some text needs them.
            Fallback::System if all_nunito() => None,
            _ => self.fallback(),
        };
        let Some(fallback) = fallback else {
            return vec![(0..text.len(), nunito)];
        };
        let bold = weight.0 >= 600;
        let coverage = |c: char| has_outline(primary, c);
        itemize(text, coverage, &fallback)
            .into_iter()
            .map(|(range, font)| {
                let id = match (font, fallback.system) {
                    (Some(f), _) if fallback.is_unifont(f) => FaceId::Unifont { plane: 0, bold },
                    (Some(f), Some(system)) => FaceId::System(system.file(f, bold)),
                    _ => nunito,
                };
                (range, id)
            })
            .collect()
    }
}

/// Which fonts have which characters (the fallback fonts, or a stand-in in tests).
pub(crate) trait Coverage {
    /// How many families there are.
    fn families(&self) -> u16;
    /// The first family with `c`.
    fn covering(&self, c: char) -> Option<u16>;
    /// Whether `family` has `c`.
    fn family_has(&self, family: u16, c: char) -> bool;
    /// The family looked in last, which only takes the characters no other font has
    /// (Unifont), if there is one.
    fn last_resort(&self) -> Option<u16> {
        None
    }
}

/// `text` in runs of one font each (`None`: Nunito, which has `primary(c)`). A word
/// Nunito has every character of is Nunito's. In another, the characters that only the
/// last resort has (or no font) are left aside: each goes to the last resort, or is
/// Nunito's missing glyph. The rest of the word is set as if they were not there: in
/// Nunito if it has all of it; else in the first other fallback that has all of it
/// (looking first at the one with the first character Nunito lacks); else character by
/// character, each in Nunito if it has it, or the first fallback that does. Joiners and
/// marks go with what they follow.
fn itemize(
    text: &str,
    primary: impl Fn(char) -> bool,
    fallback: &impl Coverage,
) -> Vec<(std::ops::Range<usize>, Option<u16>)> {
    let mut runs: Vec<(std::ops::Range<usize>, Option<u16>)> = Vec::new();
    let mut push = |range: std::ops::Range<usize>, id: Option<u16>| match runs.last_mut() {
        Some((r, last)) if *last == id && r.end == range.start => r.end = range.end,
        _ => runs.push((range, id)),
    };
    let last = fallback.last_resort();
    // Set by Nunito or a fallback before the last resort.
    let settable = |c: char| primary(c) || fallback.covering(c).is_some_and(|f| Some(f) != last);
    for word in words(text) {
        let chars = || text[word.clone()].chars().filter(|&c| !ignorable(c));
        if chars().all(&primary) {
            push(word, None);
            continue;
        }
        let rest = || chars().filter(|&c| settable(c));
        let has_all = |f: u16| rest().all(|c| fallback.family_has(f, c));
        // The fallback for all of the rest, if one has it all (none if it is Nunito's).
        let whole = match rest()
            .find(|&c| !primary(c))
            .and_then(|c| fallback.covering(c))
        {
            Some(f) if has_all(f) => Some(f),
            Some(_) => (0..fallback.families())
                .filter(|&f| Some(f) != last)
                .find(|&f| has_all(f)),
            None => None,
        };
        let mut current = None;
        for (i, c) in text[word.clone()].char_indices() {
            let at = word.start + i;
            let id = if ignorable(c) {
                current
            } else if !settable(c) {
                fallback.covering(c)
            } else if whole.is_some() {
                whole
            } else if primary(c) {
                None
            } else {
                fallback.covering(c)
            };
            current = id;
            push(at..at + c.len_utf8(), id);
        }
    }
    runs
}

/// `text` cut into words and the spaces between them (byte ranges).
fn words(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut space = None;
    for (i, c) in text.char_indices() {
        let s = c.is_whitespace();
        if space.is_some_and(|was| was != s) {
            out.push(start..i);
            start = i;
        }
        space = Some(s);
    }
    if start < text.len() {
        out.push(start..text.len());
    }
    out
}

/// Characters that only join or modify their neighbours (joiners, variation selectors,
/// tags, combining marks): they go with the font of what they follow.
fn ignorable(c: char) -> bool {
    matches!(c,
        '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FE00}'..='\u{FE0F}'
        | '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}'
        | '\u{0300}'..='\u{036F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}'
        | '\u{1F3FB}'..='\u{1F3FF}')
}

/// How near, in ems, a stand-in's advance is to the obfuscated glyph's: either side of
/// the nearest stand-in's, a span as wide as vanilla's one-unit step (its default font
/// has 8 units to the em, and picks among glyphs of one rounded-up advance).
const OBF_NEAR: f32 = 1.0 / 16.0;
/// The fewest stand-ins a glyph has (where its font has as many): a glyph with few
/// others near its width (a wide 'W') takes the nearest, so it still changes.
const OBF_FEWEST: usize = 4;
/// How often obfuscated text changes with Reduce Motion on (times a second): no more
/// than the three flashes a second that WCAG 2.3.1 allows.
pub const OBF_REDUCED_RATE: f64 = 3.0;

/// What obfuscated text is drawn as, in each font: printable ASCII, and the first 96 CJK
/// ideographs (an em wide, for CJK text in a CJK font or Unifont). A fixed few, so the
/// atlas holds at most these of each font that obfuscated text is set in, however long
/// the text runs. (Not the full-width forms: a CJK font's draw badly as distance fields.)
fn obf_chars() -> impl Iterator<Item = char> {
    ('!'..='~').chain('\u{4E00}'..='\u{4E5F}')
}

/// The font an obfuscated glyph's stand-ins come from: its own (Unifont's in plane 0,
/// where they all are).
fn obf_family(face: FaceId) -> FaceId {
    match face {
        FaceId::Unifont { bold, .. } => FaceId::Unifont { plane: 0, bold },
        f => f,
    }
}

/// A glyph obfuscated text may be drawn as.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObfCandidate {
    /// In ems.
    pub advance: f32,
    pub face: FaceId,
    pub id: u16,
}

impl ObfCandidate {
    fn key(&self) -> (FaceId, u16) {
        (self.face, self.id)
    }
}

/// One font's stand-ins ([`obf_chars`] in it), by advance.
#[derive(Debug, PartialEq)]
pub struct ObfPool {
    family: FaceId,
    glyphs: Vec<ObfCandidate>,
}

impl ObfPool {
    /// The stand-ins for a glyph `advance` ems wide (`start`, `len`): those within
    /// [`OBF_NEAR`] of the nearest one's advance, so a glyph none is as wide as still
    /// changes, and the next nearest while they are fewer than [`OBF_FEWEST`]. A glyph
    /// narrower than that (a mark) has none, and is not drawn.
    fn near(&self, advance: f32) -> (u32, u32) {
        let g = &self.glyphs;
        if g.is_empty() || advance.is_nan() || advance < OBF_NEAR {
            return (0, 0);
        }
        let i = g.partition_point(|c| c.advance < advance);
        let nearest = match (i.checked_sub(1), g.get(i)) {
            (Some(b), Some(a)) if advance - g[b].advance <= a.advance - advance => g[b].advance,
            (Some(b), None) => g[b].advance,
            (_, Some(a)) => a.advance,
            (None, None) => return (0, 0),
        };
        let mut lo = g.partition_point(|c| c.advance < nearest - OBF_NEAR);
        let mut hi = g.partition_point(|c| c.advance <= nearest + OBF_NEAR);
        while hi - lo < OBF_FEWEST && (lo > 0 || hi < g.len()) {
            let below = lo.checked_sub(1).map(|i| advance - g[i].advance);
            let above = g.get(hi).map(|c| c.advance - advance);
            match (below, above) {
                (Some(b), Some(a)) if b <= a => lo -= 1,
                (Some(_), None) => lo -= 1,
                _ => hi += 1,
            }
        }
        (lo as u32, (hi - lo) as u32)
    }

    /// All its stand-ins, by advance.
    pub fn glyphs(&self) -> &[ObfCandidate] {
        &self.glyphs
    }
}

/// An obfuscated glyph of a [`Line`]: each frame it is drawn as one of its stand-ins
/// (`pool`'s from `start`, `len` of them), centred in its own advance, so the line
/// neither moves nor changes width.
#[derive(Debug, Clone, PartialEq)]
pub struct ObfGlyph {
    /// Its place in the line's glyphs.
    pub index: u32,
    /// Its own advance, in pixels at the line's size.
    pub advance: f32,
    pub pool: Arc<ObfPool>,
    pub start: u32,
    pub len: u32,
}

impl ObfGlyph {
    /// Its stand-ins.
    pub fn stand_ins(&self) -> &[ObfCandidate] {
        let s = self.start as usize;
        &self.pool.glyphs[s..s + self.len as usize]
    }
}

/// How obfuscated text is drawn (`--obfuscated`): changing every frame as vanilla's
/// does, held on one pick, or as plain text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObfMode {
    Animated = 0,
    Still = 1,
    Off = 2,
}

static OBF_MODE: AtomicU8 = AtomicU8::new(ObfMode::Animated as u8);

/// Sets how obfuscated text is drawn, for the whole process.
pub fn obf_set_mode(mode: ObfMode) {
    OBF_MODE.store(mode as u8, Ordering::Relaxed);
}

/// How obfuscated text is drawn.
pub fn obf_mode() -> ObfMode {
    match OBF_MODE.load(Ordering::Relaxed) {
        0 => ObfMode::Animated,
        1 => ObfMode::Still,
        _ => ObfMode::Off,
    }
}

/// Where a run of random numbers starts for `seed` (splitmix64; never zero).
fn obf_start(seed: u64) -> u64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) | 1
}

/// Where a glyph is in the atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphSlot {
    /// `u0, v0, u1, v1`.
    pub uv: [f32; 4],
    /// The field's quad relative to the pen, in ems, y down: `x0, y0, x1, y1`.
    pub plane: [f32; 4],
}

/// A packed glyph: its block in texels and its quad.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    at: [u32; 2],
    size: [u32; 2],
    plane: [f32; 4],
}

/// What the atlas knows of a glyph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Known {
    /// In the atlas.
    Slot(GlyphSlot),
    /// Nothing to draw: no outline (a space), or no room for it.
    Blank,
    /// Not rendered yet.
    Unknown,
}

/// The distance-field atlas: RGBA8 texels (MSDF in RGB), packed in shelves. It grows (up to
/// [`MAX_ATLAS_SIZE`]) when a glyph no longer fits.
#[derive(Clone)]
pub struct GlyphAtlas {
    pub size: u32,
    pub pixels: Vec<u8>,
    /// `None` for glyphs with nothing to draw.
    glyphs: HashMap<(FaceId, u16), Option<Placed>>,
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
    /// The largest it may grow to.
    max: u32,
    /// Some glyph found no room (said once).
    full: bool,
}

impl std::fmt::Debug for GlyphAtlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlyphAtlas")
            .field("size", &self.size)
            .field("glyphs", &self.glyphs.len())
            .finish()
    }
}

/// One newly packed glyph's RGBA8 rectangle for incremental GPU texture updates.
#[derive(Debug, Clone)]
pub struct GlyphPatch {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Glyphs' fields, rendered (on any thread) to be put in an atlas.
pub struct Rendered(Vec<((FaceId, u16), Option<Field>)>);

impl std::fmt::Debug for Rendered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Rendered").field(&self.0.len()).finish()
    }
}

impl Rendered {
    /// Renders the fields of `glyphs` in parallel.
    pub fn new(fonts: &Fonts, glyphs: &[(FaceId, u16)]) -> Rendered {
        let mut todo = glyphs.to_vec();
        todo.sort_unstable();
        todo.dedup();
        ruthenium_assets::workers::prepare();
        Rendered(
            todo.into_par_iter()
                .map(|k| (k, render_glyph(fonts, k)))
                .collect(),
        )
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl GlyphAtlas {
    pub fn new(size: u32) -> GlyphAtlas {
        GlyphAtlas::growing(size, size)
    }

    /// An atlas `size` texels wide that may grow to `max`.
    pub fn growing(size: u32, max: u32) -> GlyphAtlas {
        GlyphAtlas {
            size,
            pixels: vec![0; (size * size * 4) as usize],
            glyphs: HashMap::new(),
            shelf_x: 0,
            shelf_y: 0,
            shelf_h: 0,
            max: max.max(size),
            full: false,
        }
    }

    /// What the atlas knows of a glyph.
    pub fn known(&self, key: (FaceId, u16)) -> Known {
        match self.glyphs.get(&key) {
            Some(Some(p)) => Known::Slot(self.slot(p)),
            Some(None) => Known::Blank,
            None => Known::Unknown,
        }
    }

    pub fn get(&self, key: (FaceId, u16)) -> Option<GlyphSlot> {
        match self.known(key) {
            Known::Slot(s) => Some(s),
            _ => None,
        }
    }

    fn slot(&self, p: &Placed) -> GlyphSlot {
        let size = self.size as f32;
        GlyphSlot {
            uv: [
                p.at[0] as f32 / size,
                p.at[1] as f32 / size,
                (p.at[0] + p.size[0]) as f32 / size,
                (p.at[1] + p.size[1]) as f32 / size,
            ],
            plane: p.plane,
        }
    }

    pub fn len(&self) -> usize {
        self.glyphs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    /// Adds every glyph of `text` at `weight` (shaped as one line).
    pub fn add_text(&mut self, fonts: &Fonts, weight: Weight, text: &str) {
        let line = fonts.shape(
            text,
            TextStyle {
                size: 1.0,
                weight,
                tracking: 0.0,
            },
        );
        let glyphs: Vec<(FaceId, u16)> = line.glyphs.iter().map(Glyph::key).collect();
        self.add_many(fonts, &glyphs);
    }

    /// Adds glyphs, generating their fields in parallel and packing them tallest first.
    /// Returns false if some did not fit.
    pub fn add_many(&mut self, fonts: &Fonts, glyphs: &[(FaceId, u16)]) -> bool {
        let todo: Vec<(FaceId, u16)> = glyphs
            .iter()
            .copied()
            .filter(|k| !self.glyphs.contains_key(k))
            .collect();
        self.insert(Rendered::new(fonts, &todo))
    }

    /// Releases the CPU-side RGBA8 pixel buffer once the atlas has been uploaded to the
    /// GPU (saving 4–16 MiB RSS). Incremental additions use [`Self::insert_patches`] to
    /// upload only newly packed glyph rectangles.
    pub fn drop_pixels(&mut self) {
        self.pixels = Vec::new();
    }

    /// All glyph keys currently known to the atlas (for full re-render on atlas growth).
    pub fn keys(&self) -> Vec<(FaceId, u16)> {
        self.glyphs.keys().copied().collect()
    }

    /// Maximum atlas side in texels.
    pub fn max_size(&self) -> u32 {
        self.max
    }

    /// Stable 64-bit FNV-1a fingerprint covering the bundled font data, MSDF generation
    /// parameters, weights, and initial seed strings for disk-caching the startup atlas.
    pub fn bundled_fingerprint(weights: &[Weight], texts: &[&str]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mix = |h: &mut u64, bytes: &[u8]| {
            for &b in bytes {
                *h ^= u64::from(b);
                *h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        mix(&mut h, b"ruthenium-msdf-atlas-v1");
        mix(&mut h, &EM_TEXELS.to_bits().to_le_bytes());
        mix(&mut h, &RANGE.to_bits().to_le_bytes());
        mix(&mut h, &PAD.to_bits().to_le_bytes());
        mix(&mut h, &ATLAS_SIZE.to_le_bytes());
        for &w in weights {
            mix(&mut h, &w.0.to_le_bytes());
            if let Some((_, data)) = FONTS.iter().find(|(fw, _)| *fw == w) {
                mix(&mut h, &(data.len() as u64).to_le_bytes());
                mix(&mut h, data);
            }
        }
        for t in texts {
            mix(&mut h, &(t.len() as u64).to_le_bytes());
            mix(&mut h, t.as_bytes());
        }
        h
    }

    /// Serialises a bundled-font atlas (`FaceId::Nunito` entries and occupied top rows of
    /// `pixels`) for fast startup reload without re-running MSDF generation.
    pub fn to_cache_bytes(&self, fingerprint: u64) -> Option<Vec<u8>> {
        let full_bytes = (self.size as usize)
            .checked_mul(self.size as usize)?
            .checked_mul(4)?;
        if self.pixels.len() != full_bytes {
            return None;
        }
        let used_rows = self.shelf_y.saturating_add(self.shelf_h).min(self.size);
        let pixel_bytes = (used_rows as usize)
            .checked_mul(self.size as usize)?
            .checked_mul(4)?;
        let mut entries: Vec<(u16, u16, Option<Placed>)> = Vec::with_capacity(self.glyphs.len());
        for (&(face, id), &placed) in &self.glyphs {
            let FaceId::Nunito(w) = face else {
                return None;
            };
            entries.push((w.0, id, placed));
        }
        entries.sort_unstable_by_key(|&(w, id, _)| (w, id));
        let mut out = Vec::with_capacity(44 + entries.len() * 38 + pixel_bytes);
        out.extend_from_slice(b"RUGA0001");
        out.extend_from_slice(&fingerprint.to_le_bytes());
        out.extend_from_slice(&self.size.to_le_bytes());
        out.extend_from_slice(&self.shelf_x.to_le_bytes());
        out.extend_from_slice(&self.shelf_y.to_le_bytes());
        out.extend_from_slice(&self.shelf_h.to_le_bytes());
        out.extend_from_slice(&used_rows.to_le_bytes());
        out.extend_from_slice(&[u8::from(self.full), 0, 0, 0]);
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for (w, id, placed) in entries {
            out.extend_from_slice(&w.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
            match placed {
                Some(p) => {
                    out.extend_from_slice(&[1, 0]);
                    out.extend_from_slice(&p.at[0].to_le_bytes());
                    out.extend_from_slice(&p.at[1].to_le_bytes());
                    out.extend_from_slice(&p.size[0].to_le_bytes());
                    out.extend_from_slice(&p.size[1].to_le_bytes());
                    for c in p.plane {
                        out.extend_from_slice(&c.to_bits().to_le_bytes());
                    }
                }
                None => out.extend_from_slice(&[0, 0]),
            }
        }
        out.extend_from_slice(&self.pixels[..pixel_bytes]);
        Some(out)
    }

    /// Loads an atlas saved by [`Self::to_cache_bytes`], validating magic, fingerprint,
    /// bounds, and exact byte length before returning.
    pub fn from_cache_bytes(
        bytes: &[u8],
        expected_fingerprint: u64,
        max: u32,
    ) -> Option<GlyphAtlas> {
        if bytes.len() < 44 || &bytes[0..8] != b"RUGA0001" {
            return None;
        }
        let read_u32 = |at: usize| -> Option<u32> {
            Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
        };
        let fp = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
        if fp != expected_fingerprint {
            return None;
        }
        let size = read_u32(16)?;
        if size == 0 || size > max.max(size) || !size.is_power_of_two() || size > 4096 {
            return None;
        }
        let shelf_x = read_u32(20)?;
        let shelf_y = read_u32(24)?;
        let shelf_h = read_u32(28)?;
        let used_rows = read_u32(32)?;
        if shelf_x > size + 1 || shelf_y > size || used_rows > size {
            return None;
        }
        let full = bytes[36] != 0;
        let count = read_u32(40)? as usize;
        let mut cursor = 44usize;
        let mut glyphs = HashMap::with_capacity(count);
        for _ in 0..count {
            let hdr = bytes.get(cursor..cursor + 6)?;
            cursor += 6;
            let w = u16::from_le_bytes([hdr[0], hdr[1]]);
            let id = u16::from_le_bytes([hdr[2], hdr[3]]);
            let has_placed = hdr[4] != 0;
            let placed = if has_placed {
                let p = bytes.get(cursor..cursor + 32)?;
                cursor += 32;
                let u = |o: usize| u32::from_le_bytes(p[o..o + 4].try_into().expect("4 bytes"));
                let at = [u(0), u(4)];
                let gsize = [u(8), u(12)];
                if at[0].checked_add(gsize[0])? > size || at[1].checked_add(gsize[1])? > size {
                    return None;
                }
                let plane = [
                    f32::from_bits(u(16)),
                    f32::from_bits(u(20)),
                    f32::from_bits(u(24)),
                    f32::from_bits(u(28)),
                ];
                Some(Placed {
                    at,
                    size: gsize,
                    plane,
                })
            } else {
                None
            };
            glyphs.insert((FaceId::Nunito(Weight(w)), id), placed);
        }
        let pixel_bytes = (used_rows as usize)
            .checked_mul(size as usize)?
            .checked_mul(4)?;
        if bytes.len().checked_sub(cursor)? != pixel_bytes {
            return None;
        }
        let full_bytes = (size as usize).checked_mul(size as usize)?.checked_mul(4)?;
        let mut pixels = vec![0u8; full_bytes];
        pixels[..pixel_bytes].copy_from_slice(&bytes[cursor..]);
        Some(GlyphAtlas {
            size,
            pixels,
            glyphs,
            shelf_x,
            shelf_y,
            shelf_h,
            max: max.max(size),
            full,
        })
    }

    /// Packs newly rendered glyphs into the current atlas size without touching `self.pixels`,
    /// returning per-glyph RGBA8 rectangles for incremental GPU upload. Returns `Err(all_keys)`
    /// if the current atlas size cannot fit a glyph and may still grow (`self.size < self.max`),
    /// so the caller can render a doubled atlas off-thread.
    pub fn insert_patches(
        &mut self,
        rendered: Rendered,
    ) -> Result<Vec<GlyphPatch>, Vec<(FaceId, u16)>> {
        let mut fields: Vec<((FaceId, u16), Option<Field>)> = rendered
            .0
            .into_iter()
            .filter(|(k, _)| !self.glyphs.contains_key(k))
            .collect();
        fields.sort_by(|a, b| {
            let h = |f: &Option<Field>| f.as_ref().map_or(0, |f| f.h);
            h(&b.1).cmp(&h(&a.1)).then(a.0.cmp(&b.0))
        });
        // Dry-run shelf packing first so a needed grow leaves `self` untouched.
        let (mut sx, mut sy, mut sh) = (self.shelf_x, self.shelf_y, self.shelf_h);
        let mut placements: Vec<Option<(u32, u32)>> = Vec::with_capacity(fields.len());
        for (_, field) in &fields {
            let Some(f) = field else {
                placements.push(None);
                continue;
            };
            let (mut x, mut y, mut shelf) = (sx, sy, sh);
            if x + f.w > self.size {
                y += shelf + 1;
                x = 0;
                shelf = 0;
            }
            if y + f.h <= self.size && f.w <= self.size {
                sx = x + f.w + 1;
                sy = y;
                sh = shelf.max(f.h);
                placements.push(Some((x, y)));
            } else if self.size < self.max {
                let mut all: Vec<(FaceId, u16)> = self.glyphs.keys().copied().collect();
                all.extend(fields.into_iter().map(|(k, _)| k));
                return Err(all);
            } else {
                if !self.full {
                    eprintln!("[ui] the glyph atlas is full; some text is left out");
                    self.full = true;
                }
                placements.push(None);
            }
        }
        self.shelf_x = sx;
        self.shelf_y = sy;
        self.shelf_h = sh;
        let mut patches = Vec::new();
        for ((key, field), pos) in fields.into_iter().zip(placements) {
            match (field, pos) {
                (Some(f), Some((ax, ay))) => {
                    let mut rgba = Vec::with_capacity((f.w * f.h * 4) as usize);
                    for p in &f.texels {
                        rgba.extend_from_slice(p);
                        rgba.push(255);
                    }
                    self.glyphs.insert(
                        key,
                        Some(Placed {
                            at: [ax, ay],
                            size: [f.w, f.h],
                            plane: f.plane,
                        }),
                    );
                    patches.push(GlyphPatch {
                        x: ax,
                        y: ay,
                        w: f.w,
                        h: f.h,
                        rgba,
                    });
                }
                _ => {
                    self.glyphs.insert(key, None);
                }
            }
        }
        Ok(patches)
    }

    /// Puts rendered glyphs in, tallest first, growing the atlas when they don't fit.
    /// Returns false if some found no room even so (they are left blank).
    pub fn insert(&mut self, rendered: Rendered) -> bool {
        let mut fields: Vec<((FaceId, u16), Option<Field>)> = rendered
            .0
            .into_iter()
            .filter(|(k, _)| !self.glyphs.contains_key(k))
            .collect();
        // Tallest first packs shelves tightly; ties by key keep the layout deterministic.
        fields.sort_by(|a, b| {
            let h = |f: &Option<Field>| f.as_ref().map_or(0, |f| f.h);
            h(&b.1).cmp(&h(&a.1)).then(a.0.cmp(&b.0))
        });
        let mut all = true;
        for (key, field) in fields {
            all &= self.place(key, field);
        }
        all
    }

    /// Room for a `w` x `h` block, or `None` if the atlas is full.
    fn pack(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        loop {
            let (mut x, mut y, mut shelf) = (self.shelf_x, self.shelf_y, self.shelf_h);
            if x + w > self.size {
                y += shelf + 1;
                x = 0;
                shelf = 0;
            }
            if y + h <= self.size && w <= self.size {
                self.shelf_x = x + w + 1;
                self.shelf_y = y;
                self.shelf_h = shelf.max(h);
                return Some((x, y));
            }
            if !self.grow() {
                return None;
            }
        }
    }

    /// Doubles the atlas's side, keeping what is in it where it is. False at the most.
    fn grow(&mut self) -> bool {
        if self.size >= self.max {
            return false;
        }
        let (old, new) = (self.size as usize, (self.size * 2).min(self.max) as usize);
        let mut pixels = vec![0; new * new * 4];
        for y in 0..old {
            pixels[y * new * 4..(y * new + old) * 4]
                .copy_from_slice(&self.pixels[y * old * 4..(y + 1) * old * 4]);
        }
        self.pixels = pixels;
        self.size = new as u32;
        true
    }

    /// Generates one glyph's field, if it isn't there yet. Returns false if it did not fit.
    pub fn add(&mut self, fonts: &Fonts, key: (FaceId, u16)) -> bool {
        self.add_many(fonts, &[key])
    }

    fn place(&mut self, key: (FaceId, u16), field: Option<Field>) -> bool {
        let Some(f) = field else {
            self.glyphs.insert(key, None);
            return true;
        };
        let Some((ax, ay)) = self.pack(f.w, f.h) else {
            if !self.full {
                eprintln!("[ui] the glyph atlas is full; some text is left out");
                self.full = true;
            }
            self.glyphs.insert(key, None);
            return false;
        };
        for y in 0..f.h {
            for x in 0..f.w {
                let i = (((ay + y) * self.size + ax + x) * 4) as usize;
                let p = f.texels[(y * f.w + x) as usize];
                self.pixels[i..i + 3].copy_from_slice(&p);
                self.pixels[i + 3] = 255;
            }
        }
        self.glyphs.insert(
            key,
            Some(Placed {
                at: [ax, ay],
                size: [f.w, f.h],
                plane: f.plane,
            }),
        );
        true
    }
}

/// One glyph's distance field before packing.
struct Field {
    w: u32,
    h: u32,
    texels: Vec<[u8; 3]>,
    plane: [f32; 4],
}

/// Draws a glyph's outline, in its font's units; none if the font has none for it.
fn draw(face: &Face, glyph: u16, pen: &mut dyn PathSink) -> Option<()> {
    let glyph = face.outline_glyphs().get(GlyphId::from(glyph))?;
    glyph
        .draw(&DrawOptions::new(), DrawMemory::Scratch, pen)
        .ok()?;
    Some(())
}

/// The box round an outline's points, control points and all (`x_min, y_min, x_max,
/// y_max`); none before the first.
#[derive(Default)]
struct Bounds(Option<[f64; 4]>);

impl Bounds {
    fn take(&mut self, x: f32, y: f32) -> Point {
        let (x, y) = (f64::from(x), f64::from(y));
        let b = self.0.get_or_insert([x, y, x, y]);
        *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        Point::new(x, y)
    }
}

impl PathSink for Bounds {
    fn move_to(&mut self, x: f32, y: f32) {
        self.take(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.take(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.take(x1, y1);
        self.take(x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.take(x1, y1);
        self.take(x2, y2);
        self.take(x, y);
    }
    fn close(&mut self) {}
}

/// An outline as fdsm takes it, and its box.
#[derive(Default)]
struct Outline {
    shape: Shape<Contour>,
    bounds: Bounds,
    start: Point,
    last: Point,
}

impl Outline {
    fn push(&mut self, segment: Segment, end: Point) {
        if let Some(contour) = self.shape.contours.last_mut() {
            contour.segments.push(segment);
        }
        self.last = end;
    }
}

impl PathSink for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.bounds.take(x, y);
        self.last = self.start;
        self.shape.contours.push(Contour::default());
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let end = self.bounds.take(x, y);
        self.push(Segment::line(self.last, end), end);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let control = self.bounds.take(x1, y1);
        let end = self.bounds.take(x, y);
        self.push(Segment::quad(self.last, control, end), end);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let c1 = self.bounds.take(x1, y1);
        let c2 = self.bounds.take(x2, y2);
        let end = self.bounds.take(x, y);
        self.push(Segment::cubic(self.last, c1, c2, end), end);
    }
    /// An open contour's fill runs out through its gap: a line back to its start.
    fn close(&mut self) {
        if self.last != self.start {
            self.push(Segment::line(self.last, self.start), self.start);
        }
    }
}

/// The MSDF of one glyph, or `None` if it has no outline.
///
/// A system font's contours may overlap (a variable file keeps its overlaps), so its
/// field is made from the parts of its edges that are on the outline's edge
/// ([`overlap::visible`]). Nunito's static files have no overlaps, and Unifont's outlines
/// go round its pixels, so theirs are made from the outline as it is.
fn render_glyph(fonts: &Fonts, key: (FaceId, u16)) -> Option<Field> {
    let (shape, w, h, plane) = placed(fonts, key)?;
    let cut = matches!(key.0, FaceId::System(_)) && overlap::enabled();
    Some(Field {
        w,
        h,
        texels: msdf(shape, w, h, cut),
        plane,
    })
}

/// A glyph's outline in its field's texels (y down, with the padding), the field's size,
/// and its plane: where the field lies from the pen, in ems.
fn placed(fonts: &Fonts, key: (FaceId, u16)) -> Option<(Shape<Contour>, u32, u32, [f32; 4])> {
    let (mut shape, [x_min, y_min, x_max, y_max], upem) = fonts.outline(key)?;
    let s = EM_TEXELS / upem;
    let w = ((x_max - x_min) * s + 2.0 * PAD).ceil() as u32;
    let h = ((y_max - y_min) * s + 2.0 * PAD).ceil() as u32;
    // Font units (y up) to field texels (y down), with the padding.
    let m = nalgebra::Matrix3::new(
        s,
        0.0,
        PAD - x_min * s,
        0.0,
        -s,
        PAD + y_max * s,
        0.0,
        0.0,
        1.0,
    );
    shape.transform(&nalgebra::Affine2::from_matrix_unchecked(m));
    let x0 = (x_min / upem - PAD / EM_TEXELS) as f32;
    let y0 = (-y_max / upem - PAD / EM_TEXELS) as f32;
    let plane = [
        x0,
        y0,
        x0 + (f64::from(w) / EM_TEXELS) as f32,
        y0 + (f64::from(h) / EM_TEXELS) as f32,
    ];
    Some((shape, w, h, plane))
}

/// The `w` x `h` MSDF of an outline in texels, as fdsm makes it (edges coloured, error
/// and sign corrected); with `cut`, from the parts of its edges that are on its edge, as
/// [`overlap::visible`] leaves them (where any are hidden). The sign comes from the whole
/// outline's fill either way.
fn msdf(shape: Shape<Contour>, w: u32, h: u32, cut: bool) -> Vec<[u8; 3]> {
    let cut = if cut { overlap::visible(&shape) } else { None };
    let colored = Shape::edge_coloring_simple(shape, 0.03, 0x5275_7468);
    let prepared = colored.prepare();
    let cut = cut.map(|c| Shape::edge_coloring_simple(c, 0.03, 0x5275_7468));
    let cut_prepared = cut.as_ref().map(|c| c.prepare());
    let (edges, edges_prepared) = match (&cut, &cut_prepared) {
        (Some(c), Some(p)) => (c, p),
        _ => (&colored, &prepared),
    };
    let mut field = Rgb32FImage::new(w, h);
    generate_msdf(edges_prepared, RANGE, &mut field);
    correct_error_msdf(
        &mut field,
        edges,
        edges_prepared,
        RANGE,
        &ErrorCorrectionConfig::default(),
    );
    correct_sign_msdf(&mut field, &prepared, FillRule::Nonzero);
    field
        .pixels()
        .map(|p| p.0.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8))
        .collect()
}

/// One glyph to draw, in window pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphQuad {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    /// Straight-alpha RGBA.
    pub color: [f32; 4],
    /// The field's range in screen pixels at this size (for the edge's sharpness).
    pub range: f32,
    pub clip: crate::Clip,
}

impl GlyphQuad {
    /// The part of it at `rect` (inside its own), with its part of the atlas.
    fn part(&self, rect: [f32; 4]) -> GlyphQuad {
        let ([x0, y0, x1, y1], [u0, v0, u1, v1]) = (self.rect, self.uv);
        let u = |x: f32| u0 + (u1 - u0) * (x - x0) / (x1 - x0);
        let v = |y: f32| v0 + (v1 - v0) * (y - y0) / (y1 - y0);
        GlyphQuad {
            rect,
            uv: [u(rect[0]), v(rect[1]), u(rect[2]), v(rect[3])],
            ..*self
        }
    }
}

/// Glyph quads for one frame.
#[derive(Debug)]
pub struct TextList {
    quads: Vec<GlyphQuad>,
    clip: crate::Clip,
    /// Glyphs left out because the atlas doesn't have them yet.
    missing: Vec<(FaceId, u16)>,
    /// The numbers obfuscated glyphs are picked by (xorshift64): drawn on from one frame
    /// to the next, as vanilla's `Font.random` is.
    obf_random: u64,
    /// How obfuscated text is drawn ([`obf_mode`] as the frame began).
    obf_mode: ObfMode,
}

impl Default for TextList {
    fn default() -> TextList {
        TextList::new()
    }
}

impl TextList {
    pub fn new() -> TextList {
        TextList {
            quads: Vec::with_capacity(256),
            clip: crate::Clip::NONE,
            missing: Vec::new(),
            obf_random: obf_start(0),
            obf_mode: obf_mode(),
        }
    }

    /// Empties the list for the next frame. Obfuscated text picks anew, unless it is
    /// held (`--obfuscated still`).
    pub fn clear(&mut self) {
        self.quads.clear();
        self.clip = crate::Clip::NONE;
        self.missing.clear();
        self.obf_mode = obf_mode();
        if self.obf_mode == ObfMode::Still {
            self.obf_random = obf_start(0);
        }
    }

    /// Obfuscated text drawn from now on picks by `seed`: the same seed and the same
    /// text draw the same glyphs.
    pub fn obf_seed(&mut self, seed: u64) {
        let held = self.obf_mode == ObfMode::Still;
        self.obf_random = obf_start(if held { 0 } else { seed });
    }

    /// With Reduce Motion on: obfuscated text drawn from now on changes only
    /// [`OBF_REDUCED_RATE`] times a second, by `time` (seconds).
    pub fn obf_reduce_motion(&mut self, time: f64) {
        self.obf_seed((time * OBF_REDUCED_RATE).floor() as u64);
    }

    /// The next number below `below` (more than 0) for picking obfuscated glyphs.
    fn obf_next(&mut self, below: u32) -> u32 {
        let r = &mut self.obf_random;
        *r ^= *r << 13;
        *r ^= *r >> 7;
        *r ^= *r << 17;
        (*r % u64::from(below)) as u32
    }

    /// The glyphs left out since the last clear because the atlas doesn't have them yet
    /// (each once), for the atlas to take in.
    pub fn take_missing(&mut self) -> Vec<(FaceId, u16)> {
        let mut m = std::mem::take(&mut self.missing);
        m.sort_unstable();
        m.dedup();
        m
    }

    /// Multiplies the opacity of every glyph so far by `k`.
    pub fn fade_all(&mut self, k: f32) {
        self.fade_from(0, k);
    }

    /// Multiplies the opacity of the glyphs from the `from`-th on by `k`.
    pub fn fade_from(&mut self, from: usize, k: f32) {
        for q in self.quads.iter_mut().skip(from) {
            q.clip.opacity *= k;
        }
    }

    /// For a colour picker's card over a page: the glyphs from the `from`-th on fade by
    /// `k` (as the veil over them does), and those that reach into `cover` (pixels:
    /// left, top, right, bottom) go, as text is drawn after every shape.
    pub fn colour_cover(&mut self, from: usize, k: f32, cover: [f32; 4]) {
        let mut i = 0;
        self.quads.retain(|q| {
            i += 1;
            let r = q.rect;
            i <= from
                || r[2] <= cover[0]
                || r[0] >= cover[2]
                || r[3] <= cover[1]
                || r[1] >= cover[3]
        });
        for q in self.quads.iter_mut().skip(from) {
            q.clip.opacity *= k;
        }
    }

    /// For a card drawn over what is there so far, this opaque: as text is drawn after
    /// every shape, the parts of the glyphs under `cover` (pixels: left, top, right,
    /// bottom) fade by its `opacity`, and go under an opaque one. A glyph that reaches
    /// out of it is cut at its edge.
    pub fn cover(&mut self, cover: [f32; 4], opacity: f32) {
        let seen = 1.0 - opacity.clamp(0.0, 1.0);
        for i in 0..self.quads.len() {
            let q = self.quads[i];
            let [x0, y0, x1, y1] = q.rect;
            let (cx0, cy0) = (x0.max(cover[0]), y0.max(cover[1]));
            let (cx1, cy1) = (x1.min(cover[2]), y1.min(cover[3]));
            if cx0 >= cx1 || cy0 >= cy1 {
                continue;
            }
            // What sticks out of it: over and under it, then beside it.
            let parts = [
                [x0, y0, x1, cy0],
                [x0, cy1, x1, y1],
                [x0, cy0, cx0, cy1],
                [cx1, cy0, x1, cy1],
            ];
            for part in parts {
                if part[0] < part[2] && part[1] < part[3] {
                    self.quads.push(q.part(part));
                }
            }
            let mut under = q.part([cx0, cy0, cx1, cy1]);
            under.clip.opacity *= seen;
            self.quads[i] = under;
        }
        if seen <= 0.0 {
            self.quads.retain(|q| q.clip.opacity > 0.0);
        }
    }

    /// The clip for glyphs added from now on.
    pub fn set_clip(&mut self, clip: crate::Clip) {
        self.clip = clip;
    }

    /// The clip glyphs are added with.
    pub fn clip(&self) -> crate::Clip {
        self.clip
    }

    pub fn quads(&self) -> &[GlyphQuad] {
        &self.quads
    }

    /// Draws `line` with its baseline's left end at `(x, y)` pixels. Glyphs missing from
    /// the atlas are skipped (and noted, see [`TextList::take_missing`]).
    pub fn line(&mut self, atlas: &GlyphAtlas, line: &Line, x: f32, y: f32, color: [f32; 4]) {
        self.line_scaled(atlas, line, x, y, 1.0, color);
    }

    /// Like [`TextList::line`], `scale` times the size it was shaped at (for small
    /// animated changes; shape it again for a new size).
    pub fn line_scaled(
        &mut self,
        atlas: &GlyphAtlas,
        line: &Line,
        x: f32,
        y: f32,
        scale: f32,
        color: [f32; 4],
    ) {
        let size = line.size * scale;
        let range = (RANGE / EM_TEXELS) as f32 * size;
        let mut obf = match self.obf_mode {
            ObfMode::Off => &[][..],
            _ => &line.obf[..],
        };
        for (i, g) in line.glyphs.iter().enumerate() {
            // An obfuscated glyph is one of its stand-ins, centred in its advance.
            let mut stand_in = None;
            let (key, dx) = match obf.split_first() {
                Some((o, rest)) if o.index as usize == i => {
                    obf = rest;
                    if o.len == 0 {
                        continue;
                    }
                    let c = o.stand_ins()[self.obf_next(o.len) as usize];
                    stand_in = Some(o);
                    (c.key(), 0.5 * (o.advance - c.advance * line.size))
                }
                _ => (g.key(), 0.0),
            };
            let slot = match atlas.known(key) {
                Known::Slot(s) => s,
                Known::Blank => continue,
                Known::Unknown => {
                    // All of a glyph's stand-ins are asked for at once: they are few.
                    match stand_in {
                        Some(o) => self
                            .missing
                            .extend(o.stand_ins().iter().map(ObfCandidate::key)),
                        None => self.missing.push(key),
                    }
                    continue;
                }
            };
            let (gx, gy) = (g.x + dx, g.y);
            let [px0, py0, px1, py1] = slot.plane.map(|v| v * size);
            let (ox, oy) = (x + gx * scale, y + gy * scale);
            self.quads.push(GlyphQuad {
                rect: [ox + px0, oy + py0, ox + px1, oy + py1],
                uv: slot.uv,
                color,
                range,
                clip: self.clip,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`nunitos_fields_are_unchanged`]'s hash, made before the fallback fonts' fields were
    /// cut (at 5af5359).
    const NUNITO_FIELDS: u64 = 0x5515_e6c0_f30c_5e61;

    /// A label asked for again is the line shaped the first time, not shaped again; other
    /// words or another style are another line; and the lines kept are bounded.
    #[test]
    fn a_kept_line_is_shaped_once() {
        let fonts = Fonts::nunito(&[Weight::REGULAR, Weight::SEMIBOLD]);
        let style = |size, weight| TextStyle {
            size,
            weight,
            tracking: 0.0,
        };
        let regular = style(14.5, Weight::REGULAR);
        let a = fonts.shape_kept("12 Chunks", regular);
        assert_eq!(*a, fonts.shape("12 Chunks", regular));
        assert!(Arc::ptr_eq(&a, &fonts.shape_kept("12 Chunks", regular)));
        for other in [style(15.0, Weight::REGULAR), style(14.5, Weight::SEMIBOLD)] {
            let b = fonts.shape_kept("12 Chunks", other);
            assert!(!Arc::ptr_eq(&a, &b));
            assert_eq!(*b, fonts.shape("12 Chunks", other));
        }
        let tracked = TextStyle {
            tracking: 0.08,
            ..regular
        };
        assert!(fonts.shape_kept("12 Chunks", tracked).width > a.width);
        assert!(!Arc::ptr_eq(&a, &fonts.shape_kept("13 Chunks", regular)));
        assert_eq!(fonts.kept.lock().unwrap().lines.len(), 5);
        // Words that change every time (a counter's) do not pile up.
        for i in 0..2 * KEPT_LINES {
            fonts.shape_kept(&i.to_string(), regular);
            assert!(fonts.kept.lock().unwrap().lines.len() <= KEPT_LINES);
        }
        // Forgotten or not, the answer is the same line of glyphs.
        assert_eq!(*fonts.shape_kept("12 Chunks", regular), *a);
    }

    /// FNV-1a over every field of every glyph of the bundled weights: Nunito's fields
    /// are as they were before fallback fonts' overlapping outlines were handled.
    #[test]
    fn nunitos_fields_are_unchanged() {
        let weights = [
            Weight::REGULAR,
            Weight::MEDIUM,
            Weight::SEMIBOLD,
            Weight::EXTRABOLD,
        ];
        let fonts = Fonts::nunito(&weights);
        let keys: Vec<(FaceId, u16)> = weights
            .iter()
            .flat_map(|&w| {
                let glyphs = fonts.face(w).num_glyphs() as u16;
                (0..glyphs).map(move |g| (FaceId::Nunito(w), g))
            })
            .collect();
        let rendered = Rendered::new(&fonts, &keys);
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for &b in bytes {
                hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        let mut fields = 0;
        for ((face, id), field) in &rendered.0 {
            eat(&[matches!(face, FaceId::Nunito(w) if *w == Weight::REGULAR) as u8]);
            eat(&id.to_le_bytes());
            let Some(f) = field else { continue };
            fields += 1;
            eat(&f.w.to_le_bytes());
            eat(&f.h.to_le_bytes());
            for p in f.plane {
                eat(&p.to_bits().to_le_bytes());
            }
            for t in &f.texels {
                eat(t);
            }
        }
        eprintln!(
            "{fields} fields of {} glyphs, hash {hash:#018x}",
            rendered.0.len()
        );
        assert_eq!(hash, NUNITO_FIELDS);
    }

    /// Noto Sans CJK's variable file (CFF2, its strokes overlapping), where this system
    /// has it.
    const CJK_VARIABLE: &str = "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc";

    /// The variable CJK font's glyphs, Latin, CJK and full-width alike, are drawn as
    /// their outlines fill (every contour closed, the non-zero rule).
    #[test]
    fn a_variable_cjk_fonts_glyphs_are_drawn_whole() {
        if !std::path::Path::new(CJK_VARIABLE).exists() {
            eprintln!("no {CJK_VARIABLE}; skipped");
            return;
        }
        let system: &'static SystemFonts = Box::leak(Box::new(SystemFonts::from_files(vec![(
            CJK_VARIABLE.into(),
            None,
        )])));
        let fonts = Fonts::with_chain(
            &[Weight::REGULAR],
            Chain {
                system: Some(system),
                unifont: None,
            },
        );
        let style = TextStyle {
            size: 20.0,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        let line = fonts.shape(
            "LAN内のゲームを検索中, 强制使用Unicode字体 CJK字符 ＬＡＮｎＫ１２！？",
            style,
        );
        let mut keys: Vec<(FaceId, u16)> = line
            .glyphs
            .iter()
            .filter(|g| matches!(g.face, FaceId::System(_)))
            .map(Glyph::key)
            .collect();
        keys.sort_unstable();
        keys.dedup();
        assert!(keys.len() > 30, "{} glyphs from the font", keys.len());
        let (mut deep, mut weak, mut edge) = (0, 0, 0);
        for &key in &keys {
            let (mut shape, w, h, _) = placed(&fonts, key).expect("an outline");
            // The outline as the font means it: CFF2's contours close of themselves.
            for c in &mut shape.contours {
                let (start, end) = (c.segments[0].start(), c.segments.last().unwrap().end());
                assert_eq!(start, end, "{key:?} has an open contour");
            }
            let field = render_glyph(&fonts, key).expect("a field");
            let m = overlap::tests::misdrawn(&shape, w, h, &field.texels);
            assert_eq!(m.flipped, 0, "{key:?}: {m:?}");
            deep += m.deep;
            weak += m.inside;
            edge += m.edge;
        }
        eprintln!("{deep} samples deep inside, {weak} under half a texel; {edge} by an edge wrong");
        // Where an edge meets another at a sharp corner, the field reads a little off
        // near it, as anywhere in an MSDF (each channel runs its edge on past the corner):
        // a few samples in ten thousand.
        assert!(
            edge * 1000 < deep,
            "{edge} of {deep} samples by an edge drawn wrong"
        );
        assert!(
            weak * 500 < deep,
            "{weak} of {deep} deep samples read under half a texel"
        );
        // What the cutting costs a glyph, against fdsm's own path (a debug build runs
        // the cutting unoptimised; release, over 957 of Noto Sans CJK's glyphs: 5.2
        // against 6.6 ms a glyph).
        let time = |cut: bool| {
            let start = std::time::Instant::now();
            for &key in &keys {
                let (shape, w, h, _) = placed(&fonts, key).expect("an outline");
                std::hint::black_box(msdf(shape, w, h, cut));
            }
            start.elapsed().as_secs_f64() * 1e3 / keys.len() as f64
        };
        let (plain, cut) = (time(false), time(true));
        eprintln!("{plain:.2} ms a glyph as fdsm makes it, {cut:.2} ms cut");
        assert!(cut < 5.0 * plain, "{plain:.2} ms a glyph, {cut:.2} ms cut");
    }

    #[test]
    fn a_lines_ink_is_measured_round_its_glyphs() {
        let fonts = Fonts::new(&[Weight::SEMIBOLD]);
        let style = TextStyle {
            size: 100.0,
            weight: Weight::SEMIBOLD,
            tracking: 0.0,
        };
        let cap = fonts.cap_height(Weight::SEMIBOLD) * 100.0;
        // A capital stands on the baseline and reaches the cap height.
        let [x0, y0, x1, y1] = fonts.ink(&fonts.shape("H", style)).unwrap();
        assert!((y0 + cap).abs() < 1.0 && y1.abs() < 1.0, "{y0} {y1}");
        assert!(x0 > 0.0 && x1 < fonts.shape("H", style).width);
        // An arrow sits lower than the capitals' middle: centring it by its ink, not
        // its capitals, is what puts it in the middle of its button.
        for arrow in ["\u{2039}", "\u{203a}"] {
            let [_, y0, _, y1] = fonts.ink(&fonts.shape(arrow, style)).unwrap();
            assert!(0.5 * (y0 + y1) > -0.5 * cap + 2.0, "{arrow}: {y0} {y1}");
        }
        // Two glyphs: one box round both.
        let [a0, _, a1, _] = fonts.ink(&fonts.shape("HH", style)).unwrap();
        assert!((a0 - x0).abs() < 0.01 && a1 > x1 + 50.0);
        assert_eq!(fonts.ink(&fonts.shape(" ", style)), None);
    }

    #[test]
    fn a_kept_line_is_shaped_once_and_forgotten_a_frame_after_its_last_use() {
        let fonts = Fonts::nunito(&[Weight::REGULAR]);
        let style = TextStyle {
            size: 20.0,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        let lines = LineCache::new();
        let first = lines.shape(&fonts, "12 ms", style);
        assert_eq!(*first, fonts.shape("12 ms", style));
        // Asked again in the frame, and in the next: the very line.
        assert!(Arc::ptr_eq(&first, &lines.shape(&fonts, "12 ms", style)));
        lines.end_frame();
        assert!(Arc::ptr_eq(&first, &lines.shape(&fonts, "12 ms", style)));
        // Other words, and the same at another size or tracking, are lines of their own.
        let other = lines.shape(&fonts, "13 ms", style);
        assert_eq!(*other, fonts.shape("13 ms", style));
        let large = TextStyle {
            size: 40.0,
            ..style
        };
        assert_eq!(lines.shape(&fonts, "12 ms", large).width, 2.0 * first.width);
        let tracked = TextStyle {
            tracking: 0.1,
            ..style
        };
        assert!(lines.shape(&fonts, "12 ms", tracked).width > first.width);
        assert_eq!(lines.len(), 4);
        // A frame that asks for one of them keeps it; the frame after has only that.
        lines.end_frame();
        assert_eq!(lines.len(), 4);
        assert!(Arc::ptr_eq(&other, &lines.shape(&fonts, "13 ms", style)));
        lines.end_frame();
        assert_eq!(lines.len(), 1);
        lines.end_frame();
        assert!(lines.is_empty());
    }

    #[test]
    fn shapes_with_kerning_and_tracking() {
        let fonts = Fonts::new(&[Weight::REGULAR]);
        let style = TextStyle {
            size: 100.0,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        let av = fonts.shape("AV", style);
        let a = fonts.shape("A", style);
        let v = fonts.shape("V", style);
        assert_eq!(av.glyphs.len(), 2);
        // Kerning pulls A and V together.
        assert!(
            av.width < a.width + v.width,
            "{} vs {}",
            av.width,
            a.width + v.width
        );
        let tracked = fonts.shape(
            "AV",
            TextStyle {
                tracking: 0.1,
                ..style
            },
        );
        assert!((tracked.width - av.width - 10.0).abs() < 1e-3);
        assert!((0.6..0.8).contains(&fonts.cap_height(Weight::REGULAR)));
    }

    #[test]
    fn heavier_weights_are_wider() {
        let fonts = Fonts::new(&[Weight::REGULAR, Weight::EXTRABOLD]);
        let style = |weight| TextStyle {
            size: 100.0,
            weight,
            tracking: 0.0,
        };
        let thin = fonts.shape("RUTHENIUM", style(Weight::REGULAR));
        let bold = fonts.shape("RUTHENIUM", style(Weight::EXTRABOLD));
        assert!(bold.width > thin.width);
    }

    #[test]
    fn atlas_fields_have_inside_and_outside() {
        let fonts = Fonts::new(&[Weight::MEDIUM]);
        let mut atlas = GlyphAtlas::new(256);
        atlas.add_text(&fonts, Weight::MEDIUM, "O ");
        let line = fonts.shape(
            "O ",
            TextStyle {
                size: 1.0,
                weight: Weight::MEDIUM,
                tracking: 0.0,
            },
        );
        let o = atlas.get(line.glyphs[0].key()).expect("O has a field");
        assert_eq!(line.glyphs[0].face, FaceId::Nunito(Weight::MEDIUM));
        assert_eq!(
            atlas.known(line.glyphs[1].key()),
            Known::Blank,
            "space has none"
        );
        // The plane spans the glyph's ink plus padding; the O's ring is inside (> 0.5) and
        // its centre outside (< 0.5), as is the padding.
        let texel = |u: f32, v: f32| {
            let (x, y) = ((u * 256.0) as usize, (v * 256.0) as usize);
            let i = (y * 256 + x) * 4;
            let p = &atlas.pixels[i..i + 3];
            let mut c = [p[0], p[1], p[2]];
            c.sort();
            c[1]
        };
        let [u0, v0, u1, v1] = o.uv;
        let (cu, cv) = (0.5 * (u0 + u1), 0.5 * (v0 + v1));
        assert!(texel(cu, cv) < 128, "centre of O is outside");
        assert!(
            texel(u0 + 1.0 / 256.0, v0 + 1.0 / 256.0) < 128,
            "corner padding is outside"
        );
        // Walk right from the centre: we must cross into the ring.
        let ring = (0..40).any(|i| texel(cu + i as f32 / 256.0, cv) > 160);
        assert!(ring, "the ring is inside");
        assert!(
            o.plane[1] < 0.0 && o.plane[3] > 0.0,
            "O sits on the baseline: {:?}",
            o.plane
        );
    }

    /// A stand-in for the system's fonts: family 0 has some small capitals, family 1 has
    /// those, `ɢ` and Cyrillic, family 2 has CJK.
    struct Fake;

    impl Coverage for Fake {
        fn families(&self) -> u16 {
            3
        }

        fn covering(&self, c: char) -> Option<u16> {
            (0..3).find(|&f| self.family_has(f, c))
        }

        fn family_has(&self, family: u16, c: char) -> bool {
            let small = ('\u{1D00}'..='\u{1D2B}').contains(&c) || c == '\u{26A}' || c == '.';
            match family {
                0 => small,
                1 => small || c == '\u{262}' || ('\u{400}'..='\u{4FF}').contains(&c),
                _ => ('\u{4E00}'..='\u{9FFF}').contains(&c),
            }
        }
    }

    fn itemized(text: &str) -> Vec<(&str, Option<u16>)> {
        // Nunito, here, is ASCII and Cyrillic.
        let primary = |c: char| c.is_ascii() || ('\u{400}'..='\u{4FF}').contains(&c);
        itemize(text, primary, &Fake)
            .into_iter()
            .map(|(r, f)| (&text[r], f))
            .collect()
    }

    #[test]
    fn words_nunito_lacks_take_one_fallback_font() {
        assert_eq!(itemized("Hello there"), [("Hello there", None)]);
        // The word in small capitals, its Cyrillic `ѕ` too, from the first font that has
        // all of it (not the first with `ɪ`); the spaces and ASCII words stay Nunito's.
        assert_eq!(
            itemized("#1 ѕɪᴇɢᴇ ᴛᴇꜱᴛ"),
            [
                ("#1 ", None),
                ("ѕɪᴇɢᴇ", Some(1)),
                (" ", None),
                ("ᴛᴇ", Some(0)),
                ("ꜱ", None),
                ("ᴛ", Some(0))
            ]
        );
        // No font has the whole word: character by character, Nunito first.
        assert_eq!(
            itemized("aᴀ日b"),
            [("a", None), ("ᴀ", Some(0)), ("日", Some(2)), ("b", None)]
        );
        // Joiners and marks go with what they follow.
        assert_eq!(
            itemized("ᴀ\u{301}\u{200D}日\u{FE0F}"),
            [("ᴀ\u{301}\u{200D}", Some(0)), ("日\u{FE0F}", Some(2))]
        );
        assert_eq!(itemized(""), []);
        assert_eq!(words(" ab  c "), [0..1, 1..3, 3..5, 5..6, 6..7]);
    }

    /// `Fake`, and a fourth family looked in last (Unifont): it has ASCII, the small
    /// capitals, CJK, Ol Onal (U+1E5D0 on) and an emoji, which no other font has.
    struct WithLast;

    impl Coverage for WithLast {
        fn families(&self) -> u16 {
            4
        }

        fn covering(&self, c: char) -> Option<u16> {
            (0..4).find(|&f| self.family_has(f, c))
        }

        fn family_has(&self, family: u16, c: char) -> bool {
            match family {
                3 => {
                    c.is_ascii()
                        || Fake.family_has(1, c)
                        || Fake.family_has(2, c)
                        || ('\u{1E5D0}'..='\u{1E5FF}').contains(&c)
                        || c == '😀'
                        || c == '\u{301}'
                }
                f => Fake.family_has(f, c),
            }
        }

        fn last_resort(&self) -> Option<u16> {
            Some(3)
        }
    }

    fn itemized_last(text: &str) -> Vec<(&str, Option<u16>)> {
        let primary = |c: char| c.is_ascii() || ('\u{400}'..='\u{4FF}').contains(&c);
        itemize(text, primary, &WithLast)
            .into_iter()
            .map(|(r, f)| (&text[r], f))
            .collect()
    }

    /// The last resort takes only the characters no other font has; the rest of the word
    /// is set as it would be without them.
    #[test]
    fn the_last_resort_takes_only_what_no_other_font_has() {
        // Latin round a character only it has, and an emoji no system font has.
        assert_eq!(
            itemized_last("a\u{1E5D0}b"),
            [("a", None), ("\u{1E5D0}", Some(3)), ("b", None)]
        );
        assert_eq!(
            itemized_last("Hello😀 there"),
            [("Hello", None), ("😀", Some(3)), (" there", None)]
        );
        // Small capitals keep the whole-word rule among the system's fonts.
        assert_eq!(
            itemized_last("ѕɪᴇɢᴇ\u{1E5D0}"),
            [("ѕɪᴇɢᴇ", Some(1)), ("\u{1E5D0}", Some(3))]
        );
        assert_eq!(
            itemized_last("\u{1E5D0}ᴛᴇ\u{1E5D1}ᴛ"),
            [
                ("\u{1E5D0}", Some(3)),
                ("ᴛᴇ", Some(0)),
                ("\u{1E5D1}", Some(3)),
                ("ᴛ", Some(0))
            ]
        );
        // No system font has the rest whole: character by character, as without it.
        assert_eq!(
            itemized_last("ᴀ日\u{1E5D0}b"),
            [
                ("ᴀ", Some(0)),
                ("日", Some(2)),
                ("\u{1E5D0}", Some(3)),
                ("b", None)
            ]
        );
        // A word of its characters alone is all its.
        assert_eq!(
            itemized_last("x \u{1E5D0}\u{1E5D1}"),
            [("x ", None), ("\u{1E5D0}\u{1E5D1}", Some(3))]
        );
        // Joiners and marks go with what they follow, whichever font that is.
        assert_eq!(
            itemized_last("a\u{1E5D0}\u{301}\u{200D}b\u{301}"),
            [
                ("a", None),
                ("\u{1E5D0}\u{301}\u{200D}", Some(3)),
                ("b\u{301}", None)
            ]
        );
        assert_eq!(
            itemized_last("ᴀ\u{301}\u{1E5D0}\u{FE0F}"),
            [("ᴀ\u{301}", Some(0)), ("\u{1E5D0}\u{FE0F}", Some(3))]
        );
        // A character no font has is Nunito's missing glyph, and doesn't split the rest.
        assert_eq!(
            itemized_last("ѕɪᴇɢᴇ\u{E000}"),
            [("ѕɪᴇɢᴇ", Some(1)), ("\u{E000}", None)]
        );
        assert_eq!(
            itemized("ѕɪᴇɢᴇ\u{E000}"),
            [("ѕɪᴇɢᴇ", Some(1)), ("\u{E000}", None)]
        );
        // What Nunito has stays Nunito's.
        assert_eq!(itemized_last("Hello"), [("Hello", None)]);
    }

    #[test]
    fn the_atlas_grows_and_keeps_what_it_had() {
        let fonts = Fonts::nunito(&[Weight::REGULAR]);
        let mut atlas = GlyphAtlas::growing(64, 256);
        // "O" goes second, away from the corner, where a size change shows.
        atlas.add_text(&fonts, Weight::REGULAR, "l");
        atlas.add_text(&fonts, Weight::REGULAR, "O");
        let key = fonts
            .shape(
                "O",
                TextStyle {
                    size: 1.0,
                    weight: Weight::REGULAR,
                    tracking: 0.0,
                },
            )
            .glyphs[0]
            .key();
        let texels = |a: &GlyphAtlas| {
            let s = a.get(key).unwrap();
            let x = (s.uv[0] * a.size as f32).round() as usize;
            let y = (s.uv[1] * a.size as f32).round() as usize;
            let w = ((s.uv[2] - s.uv[0]) * a.size as f32).round() as usize;
            (0..w)
                .map(|i| a.pixels[(y * a.size as usize + x + i) * 4 + 4 * a.size as usize * 10])
                .collect::<Vec<u8>>()
        };
        let at = |a: &GlyphAtlas| a.get(key).unwrap().uv.map(|v| v * a.size as f32);
        let before = (texels(&atlas), atlas.get(key).unwrap().plane, at(&atlas));
        assert!(before.2[0] > 0.0);
        let keys = |s: &str| -> Vec<(FaceId, u16)> {
            fonts
                .shape(
                    s,
                    TextStyle {
                        size: 1.0,
                        weight: Weight::REGULAR,
                        tracking: 0.0,
                    },
                )
                .glyphs
                .iter()
                .map(Glyph::key)
                .collect()
        };
        assert!(atlas.add_many(&fonts, &keys("ABCDEFGHIJKLMNOPQRSTUVWXYZ")));
        assert!(atlas.size > 64 && atlas.size <= 256, "{}", atlas.size);
        assert_eq!(
            (texels(&atlas), atlas.get(key).unwrap().plane, at(&atlas)),
            before
        );
        // At the most, what doesn't fit is left blank, and said to be.
        assert!(!atlas.add_many(&fonts, &keys("abcdefghijklmnopqrstuvwxyz0123456789")));
        assert_eq!(atlas.size, 256);
        let line = fonts.shape(
            "z9",
            TextStyle {
                size: 1.0,
                weight: Weight::REGULAR,
                tracking: 0.0,
            },
        );
        assert!(
            line.glyphs
                .iter()
                .any(|g| atlas.known(g.key()) == Known::Blank)
        );
    }

    #[test]
    fn text_notes_the_glyphs_the_atlas_lacks() {
        let fonts = Fonts::nunito(&[Weight::REGULAR]);
        let style = TextStyle {
            size: 20.0,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        let mut atlas = GlyphAtlas::new(256);
        atlas.add_text(&fonts, Weight::REGULAR, "ab");
        let mut list = TextList::new();
        list.line(&atlas, &fonts.shape("abba c", style), 0.0, 0.0, [1.0; 4]);
        assert_eq!(list.quads().len(), 4);
        let missing = list.take_missing();
        // `c` once; the space is not asked for: it is known to have nothing to draw...
        // once it has been rendered.
        assert!(missing.len() <= 2 && !missing.is_empty(), "{missing:?}");
        atlas.insert(Rendered::new(&fonts, &missing));
        list.clear();
        list.line(&atlas, &fonts.shape("abba c", style), 0.0, 0.0, [1.0; 4]);
        assert_eq!(list.quads().len(), 5);
        assert!(list.take_missing().is_empty());
    }

    /// GNU Unifont's lines for a ring 'A' (columns 1 to 6, rows 2 to 11), 'a', a small
    /// capital, the zero-width joiner's box, a block in plane 1 that no other font has and
    /// a private-use character.
    const HEX: &str = "0041:00007E42424242424242427E00000000
0061:00000000000000003C043C44443C0000
1D00:00000000000018242442427E42420000
200D:000000007E7E7E7E7E7E7E7E00000000
01E5D0:FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF
E000:FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF
";

    fn unifont() -> &'static ruthenium_assets::Font {
        static FONT: std::sync::OnceLock<ruthenium_assets::Font> = std::sync::OnceLock::new();
        FONT.get_or_init(|| ruthenium_assets::Font::of_unihex(HEX).expect("the test's unihex"))
    }

    fn nunito_as_system() -> &'static SystemFonts {
        static FONTS: std::sync::OnceLock<SystemFonts> = std::sync::OnceLock::new();
        FONTS.get_or_init(|| {
            let path =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts/Nunito-Regular.ttf");
            SystemFonts::from_files(vec![(path, None)])
        })
    }

    /// Unifont is one family more, after the system's, and never has private-use
    /// characters.
    #[test]
    fn unifont_comes_after_the_system_fonts() {
        let both = Chain {
            system: Some(nunito_as_system()),
            unifont: Some(unifont()),
        };
        assert_eq!(both.families(), 2);
        assert_eq!(both.covering('a'), Some(0));
        assert_eq!(both.covering('\u{1E5D0}'), Some(1));
        assert_eq!(both.covering('\u{1D00}'), Some(1));
        assert_eq!(both.covering('\u{E000}'), None);
        assert_eq!(both.covering('\u{1E5D1}'), None);
        assert!(both.family_has(1, 'a') && !both.family_has(0, '\u{1E5D0}'));
        assert!(!both.family_has(1, '\u{E000}'));
        assert!(both.is_unifont(1) && !both.is_unifont(0));
        let alone = Chain {
            system: None,
            unifont: Some(unifont()),
        };
        assert_eq!(alone.families(), 1);
        assert_eq!(alone.covering('\u{1E5D0}'), Some(0));
        assert!(alone.is_unifont(0));
        let system = Chain {
            system: Some(nunito_as_system()),
            unifont: None,
        };
        assert_eq!((system.families(), system.covering('\u{1E5D0}')), (1, None));
        assert!(!system.is_unifont(1) && !system.is_unifont(0));
    }

    #[test]
    fn unifont_sets_words_at_vanillas_advances() {
        let fonts = Fonts::with_chain(
            &[Weight::REGULAR],
            Chain {
                system: Some(nunito_as_system()),
                unifont: Some(unifont()),
            },
        );
        let style = TextStyle {
            size: 16.0,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        let faces = |s: &str| -> Vec<(FaceId, u16)> {
            fonts
                .shape(s, style)
                .glyphs
                .iter()
                .map(Glyph::key)
                .collect()
        };
        let line = fonts.shape("x \u{1E5D0}\u{1E5D0}", style);
        let unifont_glyph = (
            FaceId::Unifont {
                plane: 1,
                bold: false,
            },
            0xE5D0,
        );
        assert_eq!(line.glyphs.len(), 4);
        assert_eq!(line.glyphs[0].face, FaceId::Nunito(Weight::REGULAR));
        assert_eq!(line.glyphs[2].key(), unifont_glyph);
        // 16 columns: vanilla's 9 units, 18 rows; 16 rows to the em, here 16 pixels.
        let start = line.glyphs[2].x;
        assert_eq!(line.glyphs[3].x - start, 18.0);
        assert_eq!(line.width - start, 36.0);
        assert_eq!(line.glyphs[2].y, 0.0);
        // Unifont has the 'a' too, but Nunito keeps it; joiners are left out.
        let a = faces("a")[0];
        assert_eq!(a.0, FaceId::Nunito(Weight::REGULAR));
        assert_eq!(faces("a\u{1E5D0}\u{200D}\u{FE0F}"), [a, unifont_glyph]);
        assert_eq!(
            faces("b\u{1E5D0}"),
            [
                (FaceId::Nunito(Weight::REGULAR), faces("b")[0].1),
                unifont_glyph
            ]
        );
        // Without it, Nunito's missing glyph; tracking goes between Unifont's glyphs too.
        let none = Fonts::with_fallback(&[Weight::REGULAR], nunito_as_system());
        assert_eq!(
            none.shape("\u{1E5D0}", style).glyphs[0].key(),
            (FaceId::Nunito(Weight::REGULAR), 0)
        );
        let tracked = fonts.shape(
            "\u{1E5D0}\u{1E5D0}",
            TextStyle {
                tracking: 0.5,
                ..style
            },
        );
        assert_eq!(tracked.width, 36.0 + 8.0);
        // Unifont alone (`--font-fallback unifont`) takes only what Nunito lacks.
        let alone = Fonts::with_chain(
            &[Weight::REGULAR],
            Chain {
                system: None,
                unifont: Some(unifont()),
            },
        );
        let keys: Vec<FaceId> = alone
            .shape("a\u{1D00}a", style)
            .glyphs
            .iter()
            .map(|g| g.face)
            .collect();
        let regular = FaceId::Unifont {
            plane: 0,
            bold: false,
        };
        assert_eq!(keys, [FaceId::Nunito(Weight::REGULAR), regular, a.0]);
    }

    /// Bold text (600 and up, as the system fonts' bold files) draws Unifont's glyphs as
    /// vanilla draws bold: a pixel wider, and that much further on.
    #[test]
    fn bold_unifont_is_a_pixel_wider_and_further_on() {
        let weights = [
            Weight::REGULAR,
            Weight::MEDIUM,
            Weight::SEMIBOLD,
            Weight::EXTRABOLD,
        ];
        let fonts = Fonts::with_chain(
            &weights,
            Chain {
                system: None,
                unifont: Some(unifont()),
            },
        );
        let shaped = |weight| {
            fonts.shape(
                "\u{1E5D0}\u{1E5D0}",
                TextStyle {
                    size: 16.0,
                    weight,
                    tracking: 0.0,
                },
            )
        };
        for (weight, bold) in [
            (Weight::REGULAR, false),
            (Weight::MEDIUM, false),
            (Weight(599), false),
            (Weight::SEMIBOLD, true),
            (Weight::EXTRABOLD, true),
        ] {
            let line = shaped(weight);
            let face = FaceId::Unifont { plane: 1, bold };
            assert!(line.glyphs.iter().all(|g| g.face == face), "{weight:?}");
            let advance = if bold { 19.0 } else { 18.0 };
            assert_eq!(line.glyphs[1].x, advance, "{weight:?}");
            assert_eq!(line.width, 2.0 * advance, "{weight:?}");
        }
        // Its own atlas entry: the ring's six columns and the same one to the right.
        let mut atlas = GlyphAtlas::new(256);
        let ring = |bold| (FaceId::Unifont { plane: 0, bold }, u16::from(b'A'));
        assert!(atlas.add_many(&fonts, &[ring(false), ring(true)]));
        let (thin, thick) = (
            atlas.get(ring(false)).unwrap(),
            atlas.get(ring(true)).unwrap(),
        );
        let width = |s: GlyphSlot| s.plane[2] - s.plane[0];
        assert!((width(thick) - width(thin) - 1.0 / 16.0).abs() < 1e-3);
        assert_eq!(
            (thick.plane[0], thick.plane[1]),
            (thin.plane[0], thin.plane[1])
        );
        let texel = |s: GlyphSlot, x: f32, y: f32| {
            let [u0, v0, ..] = s.uv.map(|v| v * 256.0);
            let i = (((v0 + y) as usize) * 256 + (u0 + x) as usize) * 4;
            let mut c = [atlas.pixels[i], atlas.pixels[i + 1], atlas.pixels[i + 2]];
            c.sort();
            c[1]
        };
        // 3 texels a pixel, 4 of padding: the ring's second column (the hole's first in
        // regular) is ink in bold, its third is the hole in both; its right side has two
        // columns of ink.
        let row = 4.0 + 3.0 * 5.5;
        let column = |i: f32| 4.0 + 3.0 * i + 1.5;
        assert!(texel(thin, column(1.0), row) < 100);
        assert!(texel(thick, column(1.0), row) > 160);
        assert!(texel(thin, column(2.0), row) < 100 && texel(thick, column(2.0), row) < 100);
        assert!(texel(thick, column(5.0), row) > 160 && texel(thick, column(6.0), row) > 160);
        assert!(texel(thin, column(5.0), row) > 160);
    }

    #[test]
    fn unifont_glyphs_are_drawn_from_their_pixels() {
        let fonts = Fonts::with_chain(
            &[Weight::REGULAR],
            Chain {
                system: None,
                unifont: Some(unifont()),
            },
        );
        let mut atlas = GlyphAtlas::new(256);
        let regular = FaceId::Unifont {
            plane: 0,
            bold: false,
        };
        let ring = (regular, u16::from(b'A'));
        assert!(atlas.add_many(&fonts, &[ring, (regular, 0x20)]));
        let slot = atlas.get(ring).expect("the ring has a field");
        // Columns 1 to 6 from the pen (the picture starts at its ink), rows 2 to 11 of
        // 16 with 14 above the baseline: 3 texels a row, 4 of padding around.
        let pad = (PAD / EM_TEXELS) as f32;
        let expected = [
            -pad,
            -12.0 / 16.0 - pad,
            6.0 / 16.0 + pad,
            -2.0 / 16.0 + pad,
        ];
        for (a, b) in slot.plane.iter().zip(expected) {
            assert!((a - b).abs() < 1e-3, "{:?} vs {expected:?}", slot.plane);
        }
        let [u0, v0, u1, v1] = slot.uv.map(|v| v * 256.0);
        assert_eq!((u1 - u0, v1 - v0), (26.0, 38.0));
        let texel = |x: f32, y: f32| {
            let i = (((v0 + y) as usize) * 256 + (u0 + x) as usize) * 4;
            let mut c = [atlas.pixels[i], atlas.pixels[i + 1], atlas.pixels[i + 2]];
            c.sort();
            c[1]
        };
        // In the ring's left column, its top row; the hole; the padding.
        assert!(texel(5.5, 19.0) > 160, "{}", texel(5.5, 19.0));
        assert!(texel(13.0, 5.5) > 160, "{}", texel(13.0, 5.5));
        assert!(texel(13.0, 19.0) < 100, "{}", texel(13.0, 19.0));
        assert!(texel(1.0, 1.0) < 100 && texel(24.0, 36.0) < 100);
        // Its corners are sharp: just inside one is inside.
        assert!(texel(4.5, 4.5) > 128, "{}", texel(4.5, 4.5));
        assert!(texel(3.5, 3.5) < 128, "{}", texel(3.5, 3.5));
        // A character without ink (not in this font) has nothing to draw.
        assert_eq!(atlas.known((regular, 0x20)), Known::Blank);
    }

    /// With the system's fonts (where there are any), small capitals are drawn from one.
    #[test]
    fn system_fonts_draw_what_nunito_lacks() {
        let fonts = Fonts::new(&[Weight::REGULAR]);
        let Some(system) = fallback::system().filter(|s| s.covering('\u{1D07}').is_some()) else {
            eprintln!("no system font with small capitals; skipped");
            return;
        };
        let style = TextStyle {
            size: 20.0,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        let line = fonts.shape("ѕɪᴇɢᴇ x", style);
        assert!(
            matches!(line.glyphs[0].face, FaceId::System(_)),
            "{:?}",
            line.glyphs
        );
        assert_eq!(
            line.glyphs.last().unwrap().face,
            FaceId::Nunito(Weight::REGULAR)
        );
        let mut atlas = GlyphAtlas::new(512);
        atlas.add_many(
            &fonts,
            &line.glyphs.iter().map(Glyph::key).collect::<Vec<_>>(),
        );
        assert!(atlas.get(line.glyphs[1].key()).is_some());
        assert!(!system.is_empty());
        // Heavy text takes the family's bold file, where it has one.
        let heavy = Fonts::new(&[Weight::REGULAR, Weight::EXTRABOLD]);
        let bold = heavy.shape(
            "ᴇ",
            TextStyle {
                weight: Weight::EXTRABOLD,
                ..style
            },
        );
        let regular = heavy.shape("ᴇ", style);
        let family = system.covering('\u{1D07}').unwrap();
        if system.file(family, true) != system.file(family, false) {
            assert_ne!(bold.glyphs[0].face, regular.glyphs[0].face);
        }
        // Off, they are Nunito's missing glyph.
        let plain = Fonts::nunito(&[Weight::REGULAR]).shape("ᴇ", style);
        assert_eq!(plain.glyphs[0].key(), (FaceId::Nunito(Weight::REGULAR), 0));
    }

    #[test]
    fn a_colour_pickers_card_hides_the_page_text_under_it_and_veils_the_rest() {
        let glyph = |x: f32, y: f32| GlyphQuad {
            rect: [x, y, x + 10.0, y + 10.0],
            uv: [0.0; 4],
            color: [1.0; 4],
            range: 1.0,
            clip: crate::Clip::NONE,
        };
        let mut text = TextList::new();
        // Before the page (another screen's): kept as it was.
        text.quads.push(glyph(100.0, 100.0));
        // The page: one over the card, one touching its edge from outside, one in it.
        text.quads
            .extend([glyph(0.0, 0.0), glyph(90.0, 0.0), glyph(95.0, 95.0)]);
        text.colour_cover(1, 0.5, [100.0, 100.0, 200.0, 200.0]);
        let left: Vec<_> = text
            .quads()
            .iter()
            .map(|q| (q.rect[0], q.clip.opacity))
            .collect();
        let full = crate::Clip::NONE.opacity;
        assert_eq!(left, [(100.0, full), (0.0, 0.5 * full), (90.0, 0.5 * full)]);
    }

    #[test]
    fn a_card_cuts_the_glyphs_under_it_at_its_edge_and_fades_them_as_it_comes() {
        let glyph = |x: f32, y: f32| GlyphQuad {
            rect: [x, y, x + 10.0, y + 10.0],
            uv: [0.0, 0.0, 1.0, 1.0],
            color: [1.0; 4],
            range: 1.0,
            clip: crate::Clip::NONE,
        };
        let with = |glyphs: &[GlyphQuad], opacity: f32| {
            let mut text = TextList::new();
            text.quads.extend(glyphs);
            text.cover([100.0, 100.0, 200.0, 200.0], opacity);
            text
        };
        // Beside it (touching its edge), and half under its left edge.
        let (out, half) = (glyph(90.0, 120.0), glyph(95.0, 120.0));
        let text = with(&[out, half, glyph(150.0, 150.0)], 1.0);
        assert_eq!(text.quads().len(), 2, "{:?}", text.quads());
        assert_eq!(text.quads()[0], out);
        let cut = text.quads()[1];
        assert_eq!(cut.rect, [95.0, 120.0, 100.0, 130.0]);
        assert_eq!(cut.uv, [0.0, 0.0, 0.5, 1.0]);
        // Half there: what is under it shows half, what is not as it was.
        let text = with(&[half], 0.5);
        let shown: Vec<_> = text
            .quads()
            .iter()
            .map(|q| (q.rect[0], q.rect[2], q.clip.opacity))
            .collect();
        assert_eq!(shown, [(100.0, 105.0, 0.5), (95.0, 100.0, 1.0)]);
        // A glyph round the whole card keeps its four sides.
        let around = GlyphQuad {
            rect: [50.0, 50.0, 250.0, 250.0],
            ..out
        };
        let text = with(&[around], 1.0);
        let area: f32 = text
            .quads()
            .iter()
            .map(|q| (q.rect[2] - q.rect[0]) * (q.rect[3] - q.rect[1]))
            .sum();
        assert_eq!(
            (text.quads().len(), area),
            (4, 200.0 * 200.0 - 100.0 * 100.0)
        );
    }

    fn obf_style(size: f32) -> TextStyle {
        TextStyle {
            size,
            weight: Weight::REGULAR,
            tracking: 0.0,
        }
    }

    /// Where an obfuscated glyph's stand-in `c` is drawn: centred in the glyph's advance.
    fn stand_in_rect(atlas: &GlyphAtlas, line: &Line, o: &ObfGlyph, c: &ObfCandidate) -> [f32; 4] {
        let g = line.glyphs[o.index as usize];
        let slot = atlas.get(c.key()).expect("in the atlas");
        let x = g.x + 0.5 * (o.advance - c.advance * line.size);
        let [x0, y0, x1, y1] = slot.plane.map(|v| v * line.size);
        [x + x0, g.y + y0, x + x1, g.y + y1]
    }

    /// Obfuscated text is set as the text itself; each glyph but a space's is drawn as one
    /// of its font's glyphs of about its advance (at least four to pick from), centred in
    /// its own advance; a seed picks the same ones again, and the next frame others.
    #[test]
    fn obfuscated_glyphs_are_others_of_their_advance_and_the_line_stays() {
        let fonts = Fonts::nunito(&[Weight::REGULAR]);
        let style = obf_style(20.0);
        let text = "Hidden words, AVWm il!";
        let plain = fonts.shape(text, style);
        let line = fonts.obf_shape(text, style);
        assert_eq!((&line.glyphs, line.width), (&plain.glyphs, plain.width));
        assert!(plain.obf.is_empty());
        let spaces = text.matches(' ').count();
        assert_eq!(line.obf.len(), line.glyphs.len() - spaces);
        let mut atlas = GlyphAtlas::new(1024);
        for o in &line.obf {
            let own = line.glyphs[o.index as usize];
            let ins = o.stand_ins();
            assert!(ins.len() >= OBF_FEWEST, "{o:?}");
            // (Its advance in the line is kerned: the nearest stand-in may be another's.)
            let near = |c: &ObfCandidate| {
                (c.advance * 20.0 - o.advance).abs() <= 2.0 * OBF_NEAR * 20.0 + 1e-4
            };
            assert!(ins.len() == OBF_FEWEST || ins.iter().all(near), "{o:?}");
            // (One at least is about as wide, Nunito's ASCII being as varied as it is.)
            let about = |c: &ObfCandidate| (c.advance * 20.0 - o.advance).abs() <= OBF_NEAR * 20.0;
            assert!(ins.iter().any(about), "{o:?}");
            assert!(ins.iter().all(|c| c.face == own.face));
            assert!(atlas.add_many(
                &fonts,
                &ins.iter().map(ObfCandidate::key).collect::<Vec<_>>()
            ));
        }
        let draw = |list: &mut TextList| {
            list.line(&atlas, &line, 0.0, 0.0, [1.0; 4]);
            let q: Vec<[f32; 4]> = list.quads().iter().map(|q| q.rect).collect();
            list.clear();
            q
        };
        let mut list = TextList::new();
        list.obf_mode = ObfMode::Animated;
        list.obf_seed(7);
        let first = draw(&mut list);
        assert_eq!(first.len(), line.obf.len());
        assert!(list.take_missing().is_empty());
        for (q, o) in first.iter().zip(&line.obf) {
            let at = |c: &ObfCandidate| stand_in_rect(&atlas, &line, o, c);
            assert!(o.stand_ins().iter().any(|c| at(c) == *q), "{q:?}");
        }
        // The same seed, the same glyphs; the next frame, others.
        list.obf_seed(7);
        assert_eq!(draw(&mut list), first);
        let next = draw(&mut list);
        assert_ne!(next, first);
        list.obf_seed(8);
        assert_ne!(draw(&mut list), first);
        // Held: whatever the seed, the same; off: the text itself.
        list.obf_mode = ObfMode::Still;
        list.obf_seed(9);
        let held = draw(&mut list);
        list.obf_mode = ObfMode::Still;
        list.obf_seed(10);
        assert_eq!(draw(&mut list), held);
        list.obf_mode = ObfMode::Off;
        let mut atlas_plain = atlas.clone();
        atlas_plain.add_text(&fonts, Weight::REGULAR, text);
        list.line(&atlas_plain, &line, 0.0, 0.0, [1.0; 4]);
        let off: Vec<[f32; 4]> = list.quads().iter().map(|q| q.rect).collect();
        list.clear();
        list.obf_mode = ObfMode::Off;
        list.line(&atlas_plain, &plain, 0.0, 0.0, [1.0; 4]);
        assert_eq!(list.quads().iter().map(|q| q.rect).collect::<Vec<_>>(), off);
    }

    /// Over many frames each glyph is drawn as many of its stand-ins, each now and then.
    #[test]
    fn obfuscated_glyphs_take_each_stand_in_in_turn() {
        let fonts = Fonts::nunito(&[Weight::REGULAR]);
        let line = fonts.obf_shape("o", obf_style(20.0));
        let o = &line.obf[0];
        let mut atlas = GlyphAtlas::new(1024);
        atlas.add_many(
            &fonts,
            &o.stand_ins()
                .iter()
                .map(ObfCandidate::key)
                .collect::<Vec<_>>(),
        );
        let mut list = TextList::new();
        list.obf_mode = ObfMode::Animated;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..400 {
            list.line(&atlas, &line, 0.0, 0.0, [1.0; 4]);
            seen.insert(list.quads()[0].uv.map(f32::to_bits));
            list.clear();
            list.obf_mode = ObfMode::Animated;
        }
        assert_eq!(seen.len(), o.len as usize);
    }

    /// Glyphs not in the atlas yet ask for all their stand-ins at once, and draw nothing
    /// meanwhile (not the hidden text); a mark has no stand-in and is not drawn.
    #[test]
    fn obfuscated_glyphs_ask_for_their_stand_ins_and_marks_go() {
        let fonts = Fonts::nunito(&[Weight::REGULAR]);
        let line = fonts.obf_shape("e", obf_style(20.0));
        let mut atlas = GlyphAtlas::new(1024);
        let mut list = TextList::new();
        list.line(&atlas, &line, 0.0, 0.0, [1.0; 4]);
        assert!(list.quads().is_empty());
        let mut wanted: Vec<_> = line.obf[0]
            .stand_ins()
            .iter()
            .map(ObfCandidate::key)
            .collect();
        wanted.sort_unstable();
        assert_eq!(list.take_missing(), wanted);
        atlas.add_many(&fonts, &wanted);
        list.clear();
        list.line(&atlas, &line, 0.0, 0.0, [1.0; 4]);
        assert_eq!(list.quads().len(), 1);
        assert!(list.take_missing().is_empty());
        // A combining mark set as a glyph of its own has no advance: no stand-in.
        let marked = fonts.obf_shape("x\u{301}", obf_style(20.0));
        assert_eq!(marked.glyphs.len(), 2);
        let ins: Vec<u32> = marked.obf.iter().map(|o| o.len).collect();
        assert!(ins[0] >= 4 && ins[1] == 0, "{ins:?}");
        // Spaces are left be.
        let spaced = fonts.obf_shape("a b", obf_style(20.0));
        let at: Vec<u32> = spaced.obf.iter().map(|o| o.index).collect();
        assert_eq!(at, [0, 2]);
    }

    /// A glyph's stand-ins: those within a sixteenth of an em of the nearest one's
    /// advance, and at least four.
    #[test]
    fn stand_ins_are_the_nearest_advances() {
        let pool = ObfPool {
            family: FaceId::Nunito(Weight::REGULAR),
            glyphs: [0.4, 0.45, 0.5, 0.52, 0.54, 0.56, 0.6, 0.7]
                .iter()
                .enumerate()
                .map(|(i, &advance)| ObfCandidate {
                    advance,
                    face: FaceId::Nunito(Weight::REGULAR),
                    id: i as u16,
                })
                .collect(),
        };
        // Within a sixteenth of the nearest (0.52, the narrower of two as near).
        assert_eq!(pool.near(0.53), (2, 4));
        assert_eq!(pool.near(0.57), (2, 5));
        // Fewer than four so near: the next nearest, either side.
        assert_eq!(pool.near(0.47), (0, 4));
        assert_eq!(pool.near(0.7), (4, 4));
        assert_eq!(pool.near(2.0), (4, 4));
        // A mark: none.
        assert_eq!(pool.near(0.01), (0, 0));
        assert_eq!(pool.near(f32::NAN), (0, 0));
        // As near either side: the narrower's.
        let tie = ObfPool {
            glyphs: [0.375, 0.4375, 0.46875, 0.5, 0.75, 0.78125, 0.8125, 0.875]
                .iter()
                .map(|&advance| ObfCandidate {
                    advance,
                    ..pool.glyphs[0]
                })
                .collect(),
            ..pool
        };
        assert_eq!(tie.near(0.625), (1, 4));
        let few = ObfPool {
            glyphs: pool.glyphs[..2].to_vec(),
            ..pool
        };
        assert_eq!(few.near(0.9), (0, 2));
    }

    /// In Unifont, the stand-ins are Unifont's glyphs (in plane 0), at vanilla's advances.
    #[test]
    fn unifont_text_is_obfuscated_with_unifonts_glyphs() {
        let fonts = Fonts::with_chain(
            &[Weight::REGULAR],
            Chain {
                system: None,
                unifont: Some(unifont()),
            },
        );
        let line = fonts.obf_shape("\u{1D00}", obf_style(16.0));
        let regular = FaceId::Unifont {
            plane: 0,
            bold: false,
        };
        assert_eq!(line.glyphs[0].key(), (regular, 0x1D00));
        // The ring 'A' is as wide; the 'a', a unit narrower, is the next nearest.
        let keys: Vec<_> = line.obf[0]
            .stand_ins()
            .iter()
            .map(ObfCandidate::key)
            .collect();
        assert_eq!(keys, [(regular, 0x61), (regular, 0x41)]);
        assert_eq!(
            line.obf[0].advance,
            unifont::advance(unifont(), 'A', false) * 16.0
        );
        let pool: Vec<_> = line.obf[0]
            .pool
            .glyphs()
            .iter()
            .map(ObfCandidate::key)
            .collect();
        assert_eq!(pool, [(regular, 0x61), (regular, 0x41)]);
    }

    /// Each character's advance as its line is set: they add up to the line's width, a
    /// kerned pair is measured kerned, and a mark set with its letter has none.
    #[test]
    fn advances_are_measured_as_the_line_is_set() {
        let fonts = Fonts::with_chain(
            &[Weight::REGULAR],
            Chain {
                system: Some(nunito_as_system()),
                unifont: Some(unifont()),
            },
        );
        let style = TextStyle {
            size: 16.0,
            weight: Weight::REGULAR,
            tracking: 0.05,
        };
        for text in [
            "AV AV",
            "x \u{1E5D0}\u{1E5D0}",
            "e\u{301}ab",
            "",
            "a\u{200D}b",
        ] {
            let mut out = vec![99.0];
            fonts.measure_advances(text, style, &mut out);
            assert_eq!(out.len(), 1 + text.chars().count(), "{text:?}");
            let sum: f32 = out[1..].iter().sum();
            assert!(
                (sum - fonts.shape(text, style).width).abs() < 1e-3,
                "{text:?}"
            );
        }
        let mut av = Vec::new();
        fonts.measure_advances("AV", style, &mut av);
        let alone = |s: &str| fonts.shape(s, style).width;
        assert!(av[0] < alone("A"), "kerned: {} vs {}", av[0], alone("A"));
        let mut u = Vec::new();
        fonts.measure_advances("x \u{1E5D0}\u{1E5D0}", style, &mut u);
        let track = 0.05 * 16.0;
        assert_eq!(&u[2..], [18.0 + track, 18.0 + track]);
    }

    #[test]
    fn glyph_atlas_cache_roundtrip_and_validation() {
        let fonts = Fonts::new(&[Weight::REGULAR]);
        let mut atlas = GlyphAtlas::growing(256, 512);
        let glyphs: Vec<(FaceId, u16)> = fonts
            .shape(
                "Hello 0123",
                TextStyle {
                    size: 1.0,
                    weight: Weight::REGULAR,
                    tracking: 0.0,
                },
            )
            .glyphs
            .into_iter()
            .map(|g| g.key())
            .collect();
        assert!(atlas.add_many(&fonts, &glyphs));
        let fp = GlyphAtlas::bundled_fingerprint(&[Weight::REGULAR], &["Hello 0123"]);
        let bytes = atlas.to_cache_bytes(fp).expect("serialised");
        let loaded = GlyphAtlas::from_cache_bytes(&bytes, fp, 512).expect("loaded");
        assert_eq!(loaded.size, atlas.size);
        assert_eq!(loaded.pixels, atlas.pixels);
        for key in &glyphs {
            assert_eq!(loaded.known(*key), atlas.known(*key));
        }
        assert!(GlyphAtlas::from_cache_bytes(&bytes, fp ^ 1, 512).is_none());
        assert!(GlyphAtlas::from_cache_bytes(&bytes[..bytes.len() - 1], fp, 512).is_none());
    }
}
