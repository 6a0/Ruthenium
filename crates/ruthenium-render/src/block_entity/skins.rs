//! The skins of players, of heads' owners and of mannequins: asked for as they come into
//! view, shown as their default until they are there.

use std::hash::Hash;
use std::sync::Arc;

use ruthenium_gpu::{
    Arrival, Error, ImageRegion, TextureDesc, TextureId, TextureTable, UploadError, UploadRing,
};
use ruthenium_sim::avatar::{DEFAULT_SKINS, SkinSource, default_skin};

use super::FastMap;
use super::avatar;
use crate::sky::SkyImage;

/// Skins kept on the GPU, with their capes: 48 KiB each at most.
const KEPT: usize = 512;
/// A skin's side in texels, and a cape's width (its height is half of it): what a cell of
/// a page holds ([`Cells`]).
const CELL: u32 = 64;
/// A page's side in texels.
const PAGE: u32 = CELL * TextureId::PAGE_CELLS;
const PAGE_CELLS: usize = (TextureId::PAGE_CELLS * TextureId::PAGE_CELLS) as usize;
const _: () = assert!(PAGE_CELLS == 64, "a page's cells are a bit each of a u64");
/// Frames a cell that was let go of rests before another picture takes it: whatever
/// still draws the old one has let go of it by then.
const RESTS: u64 = 8;
/// With a budget of textures ([`Skins::set_budget`]): a skin not wanted for this many
/// frames gives its textures to one that waits for them.
const UNWANTED: u64 = 120;
/// Frames after [`Skins::let_go`] in which nothing is put on the GPU: what made room
/// for a reload is not taken back before the reload has it.
const HELD_BACK: u64 = 30;

/// The default skins' pictures, in their order, below `textures/entity/player`.
/// (A bit each in [`Skins::take_wanted_defaults`].)
const _: () = assert!(DEFAULT_SKINS <= 32);

const NAMES: [&str; DEFAULT_SKINS / 2] = [
    "alex", "ari", "efe", "kai", "makena", "noor", "steve", "sunny", "zuri",
];

/// The path of a default skin's picture below `textures/entity`.
pub(super) fn default_path(index: usize) -> String {
    let arms = if is_slim(index) { "slim" } else { "wide" };
    format!("player/{arms}/{}", NAMES[index % NAMES.len()])
}

fn is_slim(index: usize) -> bool {
    index < NAMES.len()
}

/// A skin as it was found. What is missing is the default skin's.
#[derive(Debug, Clone, Default)]
pub struct LoadedSkin {
    pub body: Option<SkyImage>,
    pub cape: Option<SkyImage>,
    /// Whether the arms are the thin ones.
    pub slim: Option<bool>,
    /// The id a looked-up profile turned out to have: its default skin goes by it.
    pub id: Option<u128>,
}

const ALL_OVERLAY_LAYERS: u8 = avatar::part::HAT
    | avatar::part::JACKET
    | avatar::part::LEFT_SLEEVE
    | avatar::part::RIGHT_SLEEVE
    | avatar::part::LEFT_PANTS
    | avatar::part::RIGHT_PANTS;

/// Per-skin alpha summary computed once when a skin texture is uploaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SkinAlpha {
    /// Any texel has alpha in `26..255` (requires translucent blending).
    pub blended: bool,
    /// `[wide, slim]`: bitmask of `avatar::part::*` second-layer overlays that contain at
    /// least one visible texel (`alpha >= 26`). Blank overlays are skipped completely.
    pub visible_layers: [u8; 2],
    /// `[wide, slim]`: bitmask (`1 << avatar::limb_index`, bits `1..=6`) of inner limbs
    /// whose 6 cube faces are completely opaque (`alpha == 255`). Opaque closed cubes can
    /// draw on the backface-culled Early-Z `SOLID` pipeline without `discard`.
    pub opaque_inners: [u8; 2],
}

impl SkinAlpha {
    pub const CONSERVATIVE: SkinAlpha = SkinAlpha {
        blended: false,
        visible_layers: [ALL_OVERLAY_LAYERS; 2],
        opaque_inners: [0; 2],
    };

    /// Analyses a skin image's alpha channel for blending, non-empty outer overlays, and
    /// fully opaque inner body limbs on both wide (`arm = 4`) and slim (`arm = 3`) models.
    pub fn analyze(i: &SkyImage) -> SkinAlpha {
        let is_blended = blended(i);
        let (w, h) = (i.width as usize, i.height as usize);
        if w != h || w < 64 || !w.is_multiple_of(64) || i.rgba.len() != w * h * 4 {
            return SkinAlpha {
                blended: is_blended,
                ..SkinAlpha::CONSERVATIVE
            };
        }
        let s = w / 64;
        // Alpha `(min, max)` across the 6 UV face rectangles of a Minecraft cube
        // `(u, v, bw, bh, bd)`: top/bottom `[u+bd .. u+bd+2*bw) x [v .. v+bd)` and
        // sides `[u .. u+2*bd+2*bw) x [v+bd .. v+bd+bh)`.
        let box_alpha = |u: usize, v: usize, bw: usize, bh: usize, bd: usize| -> (u8, u8) {
            let mut mn = 255u8;
            let mut mx = 0u8;
            let mut scan = |x0: usize, y0: usize, x1: usize, y1: usize| {
                for y in (y0 * s)..(y1 * s) {
                    let row = y * w;
                    for x in (x0 * s)..(x1 * s) {
                        let a = i.rgba[(row + x) * 4 + 3];
                        mn = mn.min(a);
                        mx = mx.max(a);
                    }
                }
            };
            scan(u + bd, v, u + bd + 2 * bw, v + bd);
            scan(u, v + bd, u + 2 * bd + 2 * bw, v + bd + bh);
            (mn, mx)
        };
        let mut visible_layers = [0u8; 2];
        let mut opaque_inners = [0u8; 2];
        for (variant, bw) in [(0usize, 4usize), (1usize, 3usize)] {
            let inners = [
                (1u8, 0, 0, 8, 8, 8),     // head
                (2u8, 16, 16, 8, 12, 4),  // body
                (3u8, 40, 16, bw, 12, 4), // right_arm
                (4u8, 32, 48, bw, 12, 4), // left_arm
                (5u8, 0, 16, 4, 12, 4),   // right_leg
                (6u8, 16, 48, 4, 12, 4),  // left_leg
            ];
            let mut op = 0u8;
            for (limb, u, v, cw, ch, cd) in inners {
                if box_alpha(u, v, cw, ch, cd).0 == 255 {
                    op |= 1u8 << limb;
                }
            }
            opaque_inners[variant] = op;

            let outers = [
                (avatar::part::HAT, 32, 0, 8, 8, 8),
                (avatar::part::JACKET, 16, 32, 8, 12, 4),
                (avatar::part::RIGHT_SLEEVE, 40, 32, bw, 12, 4),
                (avatar::part::LEFT_SLEEVE, 48, 48, bw, 12, 4),
                (avatar::part::RIGHT_PANTS, 0, 32, 4, 12, 4),
                (avatar::part::LEFT_PANTS, 0, 48, 4, 12, 4),
            ];
            let mut vis = 0u8;
            for (bit, u, v, cw, ch, cd) in outers {
                if box_alpha(u, v, cw, ch, cd).1 >= 26 {
                    vis |= bit;
                }
            }
            visible_layers[variant] = vis;
        }
        SkinAlpha {
            blended: is_blended,
            visible_layers,
            opaque_inners,
        }
    }
}

/// What a skin is drawn with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Look {
    pub body: TextureId,
    pub cape: Option<TextureId>,
    pub slim: bool,
    /// It has texels that are seen through.
    pub blended: bool,
    /// Non-empty `avatar::part::*` second-layer overlay bitmask for this skin + variant.
    pub visible_layers: u8,
    /// Bitmask (`1 << limb_index`, `1..=6`) of inner limbs that are completely opaque.
    pub opaque_inners: u8,
}

#[derive(Debug)]
enum State {
    Asked,
    /// To be put on the GPU.
    Found(Box<LoadedSkin>),
    Kept {
        body: Option<(TextureId, SkinAlpha)>,
        cape: Option<TextureId>,
        slim: Option<bool>,
        default: usize,
    },
}

#[derive(Debug)]
struct Entry {
    state: State,
    /// A cape that was found with a skin and could not be put on the GPU with it: the skin
    /// is shown meanwhile.
    cape_later: Option<Box<SkyImage>>,
    /// The frame it was last wanted in.
    used: u64,
}

/// A source as its entry is found by. Every skin in view is looked up every frame, and
/// what a source holds can be long (a signed property is a thousand characters), so it
/// is hashed by its id and its name alone; sources that differ in the rest are told
/// apart when they are compared, which short-circuits on pointer identity for the same
/// `Arc<SkinSource>`.
#[derive(Debug, Eq)]
struct Wanted(Arc<SkinSource>);

impl PartialEq for Wanted {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

#[repr(transparent)]
struct WantedRef(SkinSource);

impl WantedRef {
    #[inline]
    fn from_ref(source: &SkinSource) -> &Self {
        // SAFETY: `WantedRef` is `#[repr(transparent)]` over `SkinSource`.
        unsafe { &*(source as *const SkinSource as *const Self) }
    }
}

impl PartialEq for WantedRef {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other) || self.0 == other.0
    }
}

impl Eq for WantedRef {}

fn hash_source<H: std::hash::Hasher>(source: &SkinSource, state: &mut H) {
    match source {
        SkinSource::Player { id, .. } => id.hash(state),
        SkinSource::Profile(p) => {
            p.id.hash(state);
            p.name.hash(state);
        }
    }
}

impl std::hash::Hash for Wanted {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        hash_source(&self.0, state);
    }
}

impl std::hash::Hash for WantedRef {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        hash_source(&self.0, state);
    }
}

impl std::borrow::Borrow<WantedRef> for Wanted {
    #[inline]
    fn borrow(&self) -> &WantedRef {
        WantedRef::from_ref(&self.0)
    }
}

/// See the module docs.
#[derive(Debug)]
pub(super) struct Skins {
    entries: FastMap<Wanted, Entry>,
    requests: Vec<Arc<SkinSource>>,
    /// Something was found that is not on the GPU yet.
    found: bool,
    /// Pictures that were replaced.
    old: Vec<TextureId>,
    defaults: [Option<(TextureId, SkinAlpha)>; DEFAULT_SKINS],
    /// The default skins a look was asked with that are not there, a bit each: on the
    /// fixed texture table they are made when first worn ([`Self::take_wanted_defaults`]).
    wanted_defaults: std::cell::Cell<u32>,
    frame: u64,
    /// Pointer-keyed fast cache for ready skins (`Arc::as_ptr(source) as usize`), cleared
    /// whenever entries or defaults change so steady-state `look` avoids hashing strings.
    ptr_cache: FastMap<usize, (Arc<SkinSource>, Look)>,
    /// Monotonic revision bumped whenever `ptr_cache` is invalidated (defaults, reload,
    /// new skin staged, or LRU eviction).
    rev: u64,
    /// Skin and cape textures there may be at once ([`Self::set_budget`]).
    budget: usize,
    /// The pages most skins and capes are cells of.
    cells: Cells,
    /// The frame from which what is found is put on the GPU again ([`Self::let_go`]).
    held_until: u64,
}

/// What pictures are put on the GPU with ([`OnGpu`]; the tests have a table of their own).
trait Table {
    /// Makes a texture with `rgba` in it.
    fn make(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        arrival: Arrival,
    ) -> Result<TextureId, Error>;
    fn is_ready(&self, id: TextureId) -> bool;
    fn write(&mut self, id: TextureId, region: ImageRegion, rgba: &[u8]) -> Result<(), Error>;
    fn destroy(&mut self, id: TextureId);
}

struct OnGpu<'a> {
    textures: &'a mut TextureTable,
    uploads: &'a mut UploadRing,
}

impl Table for OnGpu<'_> {
    fn make(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        arrival: Arrival,
    ) -> Result<TextureId, Error> {
        let desc = TextureDesc::rgba8(width, height);
        self.textures
            .create_with(self.uploads, desc, &[rgba], arrival)
    }

    fn is_ready(&self, id: TextureId) -> bool {
        self.textures.is_ready(id)
    }

    fn write(&mut self, id: TextureId, region: ImageRegion, rgba: &[u8]) -> Result<(), Error> {
        self.textures
            .update(self.uploads, id, &[(region, rgba)])
            .map_err(Error::Upload)
    }

    fn destroy(&mut self, id: TextureId) {
        self.textures.destroy(id);
    }
}

/// Whether a picture of this size goes in a cell of a page: a skin's, or half of that as a
/// cape's or a trim's.
pub(super) fn goes_in_a_cell(width: u32, height: u32) -> bool {
    width == CELL && (height == CELL || height == CELL / 2)
}

/// Why a picture is not on the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    /// The frame's uploads are full: nothing else goes in this frame either.
    Frame,
    /// There is no slot or no cell for it now; another picture may need none.
    Room,
    /// The GPU does not take it.
    Never,
}

impl From<Error> for Refused {
    fn from(e: Error) -> Refused {
        match e {
            Error::Upload(UploadError::Full) => Refused::Frame,
            Error::Upload(e) if e.try_again() => Refused::Room,
            e if e.try_again() => Refused::Room,
            _ => Refused::Never,
        }
    }
}

/// A new page's texels: clear.
static CLEAR_PAGE: [u8; (PAGE * PAGE * 4) as usize] = [0; (PAGE * PAGE * 4) as usize];

/// The skins', capes' and trims' pictures, many to a texture: a page is a texture of 8 by 8 cells
/// of a skin's size, and a picture is one cell of it ([`TextureId::cell`]), a cape the
/// upper half of one. A crowd's skins take a slot of the texture table for every 64 of
/// them where they took one each: on a table of 128 slots (the fixed one) a lobby's
/// players, its characters and the heads in its menus filled the table by themselves.
///
/// A picture of another size (a pack's own for a mannequin) is a texture of its own.
#[derive(Debug)]
struct Cells {
    pages: Vec<CellPage>,
    /// Cells that were let go of, with the frame from which each can be taken again.
    resting: Vec<(u64, TextureId)>,
    /// A bit for each cell of a page that pictures go in: all of them, but for
    /// [`Skins::set_page_cells`].
    used: u64,
    /// On a table of few slots: before another page is made, the skins nobody has wanted
    /// for a while give their cells back ([`Skins::make_cells`]).
    few_slots: bool,
    /// A picture found no free cell, and no page was made for it.
    wanted: bool,
    /// The next picture without a cell has a page made for it.
    grow: bool,
}

#[derive(Debug)]
struct CellPage {
    texture: TextureId,
    /// A bit for each cell that holds a picture or rests.
    taken: u64,
    /// The frame each cell's picture was staged in.
    staged: [u64; PAGE_CELLS],
}

impl Cells {
    /// Whether a picture goes in a cell, and then whether in half of one.
    fn fits(i: &SkyImage) -> Option<bool> {
        goes_in_a_cell(i.width, i.height).then_some(i.height < CELL)
    }

    /// Stages `image` ([`Self::fits`]) into a free cell. [`Refused::Room`]: not now (the
    /// page is being made, or the texture table is full); a later frame tries again.
    fn put(
        &mut self,
        table: &mut impl Table,
        image: &SkyImage,
        half: bool,
        frame: u64,
    ) -> Result<TextureId, Refused> {
        self.wake(frame);
        let used = self.used;
        let Some(page) = self.pages.iter_mut().find(|p| p.room(used)) else {
            // Every page is full, or there is none: another one, whose cells can be
            // written once it has arrived.
            if self.few_slots && !self.grow && !self.pages.is_empty() {
                self.wanted = true;
                return Err(Refused::Room);
            }
            let texture = table.make(PAGE, PAGE, &CLEAR_PAGE, Arrival::NextFrame)?;
            self.grow = false;
            self.pages.push(CellPage {
                texture,
                taken: 0,
                staged: [0; PAGE_CELLS],
            });
            return Err(Refused::Room);
        };
        if !table.is_ready(page.texture) {
            return Err(Refused::Room);
        }
        let cell = page.free_cell(used);
        let region = ImageRegion {
            mip: 0,
            x: cell % TextureId::PAGE_CELLS * CELL,
            y: cell / TextureId::PAGE_CELLS * CELL,
            width: image.width,
            height: image.height,
        };
        table.write(page.texture, region, &image.rgba)?;
        page.taken |= 1 << cell;
        page.staged[cell as usize] = frame;
        Ok(page.texture.cell(cell, half))
    }

    /// The cells that have rested until `frame` are free again.
    fn wake(&mut self, frame: u64) {
        let pages = &mut self.pages;
        self.resting.retain(|&(from, id)| {
            if from > frame {
                return true;
            }
            if let Some(p) = pages.iter_mut().find(|p| p.texture == id.page()) {
                p.taken &= !(1 << id.cell_number().unwrap_or(0));
            }
            false
        });
    }

    /// Whether a cell's picture can be drawn in `frame`: it was staged in an earlier one.
    /// (Anything that is not a cell of these pages has.)
    fn arrived(&self, id: TextureId, frame: u64) -> bool {
        let Some(cell) = id.cell_number() else {
            return true;
        };
        self.pages
            .iter()
            .find(|p| p.texture == id.page())
            .is_none_or(|p| p.staged[cell as usize] < frame)
    }

    /// Lets go of a picture: a cell rests and is taken again, a texture of its own is
    /// destroyed.
    fn release(&mut self, id: TextureId, frame: u64, destroy: impl FnOnce(TextureId)) {
        if id.is_cell() {
            self.resting.push((frame + RESTS, id));
        } else {
            destroy(id);
        }
    }

    /// Destroys the pages no cell of which is taken, but for the one the next picture
    /// goes in: the first with room, which is an empty one when the others are full (a
    /// page is made a frame before its first cell is written, and destroying it then
    /// would have the next frame make it again, for ever).
    fn trim(&mut self, mut destroy: impl FnMut(TextureId)) {
        let used = self.used;
        let mut next = false;
        self.pages.retain(|p| {
            let is_next = p.room(used) && !std::mem::replace(&mut next, true);
            if p.taken != 0 || is_next {
                return true;
            }
            destroy(p.texture);
            false
        });
    }
}

impl Default for Cells {
    fn default() -> Cells {
        Cells {
            pages: Vec::new(),
            resting: Vec::new(),
            used: u64::MAX,
            few_slots: false,
            wanted: false,
            grow: false,
        }
    }
}

impl CellPage {
    /// Whether a cell of those in use is free.
    fn room(&self, used: u64) -> bool {
        self.taken & used != used
    }

    /// The first free cell of those in use ([`Self::room`]).
    fn free_cell(&self, used: u64) -> u32 {
        (self.taken | !used).trailing_ones()
    }
}

/// A picture that can be a texture: one whose bytes are its size's.
fn whole(i: &Option<SkyImage>) -> Option<&SkyImage> {
    i.as_ref()
        .filter(|i| !i.rgba.is_empty() && i.rgba.len() == i.width as usize * i.height as usize * 4)
}

/// Whether any texel is neither clear (less than a tenth) nor whole.
fn blended(i: &SkyImage) -> bool {
    i.rgba
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| (26..255).contains(&p[3]))
}

impl Skins {
    pub fn new(defaults: [Option<(TextureId, SkinAlpha)>; DEFAULT_SKINS]) -> Skins {
        Skins {
            entries: FastMap::default(),
            requests: Vec::new(),
            found: false,
            old: Vec::new(),
            defaults,
            wanted_defaults: std::cell::Cell::new(0),
            frame: 0,
            ptr_cache: FastMap::default(),
            rev: 1,
            budget: usize::MAX,
            cells: Cells::default(),
            held_until: 0,
        }
    }

    /// Lets there be `textures` skin and cape textures of their own at most (those that
    /// are no cell of a page: pictures of another size than a skin's or a cape's), for
    /// a texture table of few slots, the fixed one. Past that a skin that was found
    /// waits, its player in a default skin, until one not wanted for [`UNWANTED`]
    /// frames is let go of. Nor is another page made while the cells of skins that long
    /// unwanted will do.
    pub fn set_budget(&mut self, textures: usize) {
        self.budget = textures;
        self.cells.few_slots = self.budgeted();
        self.invalidate_ptr_cache();
    }

    /// With a budget every look is counted, so that it is known which skin has not been
    /// wanted for longest: none is answered from the pointer cache or cached by a caller.
    fn budgeted(&self) -> bool {
        self.budget != usize::MAX
    }

    /// The skin and cape textures there are: those that are no cells.
    fn textures_kept(&self) -> usize {
        let own = |id: Option<TextureId>| usize::from(id.is_some_and(|id| !id.is_cell()));
        self.entries
            .values()
            .map(|e| match e.state {
                State::Kept { body, cape, .. } => own(body.map(|b| b.0)) + own(cape),
                _ => 0,
            })
            .sum()
    }

    /// The skin with textures that has not been wanted for longest, if that is
    /// [`UNWANTED`] frames or more.
    fn unwanted(&self) -> Option<Wanted> {
        self.entries
            .iter()
            .filter(|(_, e)| {
                e.used + UNWANTED <= self.frame
                    && matches!(e.state, State::Kept { body, cape, .. }
                        if body.is_some_and(|b| !b.0.is_cell()) || cape.is_some_and(|c| !c.is_cell()))
            })
            .min_by_key(|(s, e)| (e.used, s.0.id()))
            .map(|(s, _)| Wanted(s.0.clone()))
    }

    /// Lets go of every skin and cape with a texture of its own, to make room in a full
    /// texture table (a resource reload makes the world's textures anew before the old
    /// ones go), and says how many textures there were. The skins are asked for again
    /// by the next frame that draws them, and put on the GPU once [`HELD_BACK`] frames
    /// have passed. (The pages' cells stay: letting go of them frees no slot.)
    pub fn let_go(&mut self, textures: &mut TextureTable) -> usize {
        let mut gone = 0;
        let (cells, frame) = (&mut self.cells, self.frame);
        self.entries.retain(|_, e| {
            let State::Kept { body, cape, .. } = &e.state else {
                return true;
            };
            let ids = || body.iter().map(|b| b.0).chain(*cape);
            if ids().all(TextureId::is_cell) {
                return true;
            }
            for id in ids() {
                gone += usize::from(!id.is_cell());
                cells.release(id, frame, |id| textures.destroy(id));
            }
            false
        });
        if gone > 0 {
            self.held_until = self.frame + HELD_BACK;
            self.invalidate_ptr_cache();
        }
        gone
    }

    /// Development (`--skin-page-cells`): only the first `cells` cells of a page are
    /// used, so that a few skins already take several pages.
    pub fn set_page_cells(&mut self, cells: u32) {
        self.cells.used = match cells {
            0 => 1,
            n if n >= PAGE_CELLS as u32 => u64::MAX,
            n => (1 << n) - 1,
        };
    }

    /// The pages of cells there are, and the cells taken in them.
    pub fn pages(&self) -> usize {
        self.cells.pages.len()
    }

    pub fn cells_taken(&self) -> u32 {
        self.cells.pages.iter().map(|p| p.taken.count_ones()).sum()
    }

    /// Whether something found waits to be put on the GPU.
    pub fn waiting(&self) -> bool {
        self.found
    }

    #[inline]
    pub fn revision(&self) -> u64 {
        self.rev
    }

    #[inline]
    pub fn is_under_cap(&self) -> bool {
        self.entries.len() <= KEPT
    }

    fn invalidate_ptr_cache(&mut self) {
        self.ptr_cache.clear();
        self.rev = self.rev.wrapping_add(1);
    }

    pub fn begin(&mut self) {
        self.frame += 1;
    }

    /// The default skins' pictures after a resource reload (the old ones are destroyed
    /// by their owner).
    /// (The ones that are cells are let go of here.)
    pub fn set_defaults(&mut self, defaults: [Option<(TextureId, SkinAlpha)>; DEFAULT_SKINS]) {
        let old = std::mem::replace(&mut self.defaults, defaults);
        let cells = old.into_iter().flatten().map(|(id, _)| id);
        self.old.extend(cells.filter(|id| id.is_cell()));
        self.wanted_defaults.set(0);
        self.invalidate_ptr_cache();
    }

    /// One default skin's picture, made after the others (its owner destroys it).
    pub fn set_default(&mut self, index: usize, id: TextureId, alpha: SkinAlpha) {
        let old = self.defaults[index].replace((id, alpha));
        self.old
            .extend(old.map(|(id, _)| id).filter(|id| id.is_cell()));
        self.invalidate_ptr_cache();
    }

    /// Puts a default skin's picture in a cell of a page, where it takes no slot of its
    /// own. `false`: it is no picture for a cell, and has to be a texture
    /// ([`Self::set_default`]). One there is no cell for now is wanted again by the next
    /// look at it.
    pub fn put_default(
        &mut self,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        index: usize,
        image: &SkyImage,
    ) -> bool {
        match self.put_picture(textures, uploads, image) {
            None | Some(Err(Refused::Never)) => return false,
            Some(Ok(id)) => self.set_default(index, id, SkinAlpha::analyze(image)),
            Some(Err(_)) => {}
        }
        true
    }

    /// Default skins whose textures are destroyed: made again when next worn.
    pub fn forget_defaults(&mut self, gone: &std::collections::HashSet<TextureId>) {
        for d in &mut self.defaults {
            if d.is_some_and(|(id, _)| gone.contains(&id)) {
                *d = None;
            }
        }
        self.invalidate_ptr_cache();
    }

    /// Puts another picture drawn on a model (a trim) in a cell of the pages, if it is of
    /// a size that goes in one. Its owner lets go of it with [`Self::let_go_picture`].
    fn put_picture(
        &mut self,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        image: &SkyImage,
    ) -> Option<Result<TextureId, Refused>> {
        let half = Cells::fits(image)?;
        let mut table = OnGpu { textures, uploads };
        Some(self.cells.put(&mut table, image, half, self.frame))
    }

    /// Puts a trim's picture on the GPU, in a cell if it goes in one. `Err(true)`: not
    /// now, a later frame may; `Err(false)`: never.
    pub fn put_trim(
        &mut self,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        image: &SkyImage,
    ) -> Result<TextureId, bool> {
        self.put_picture(textures, uploads, image)
            .unwrap_or_else(|| {
                let mut table = OnGpu { textures, uploads };
                let (w, h) = (image.width, image.height);
                Ok(table.make(w, h, &image.rgba, Arrival::NextFrame)?)
            })
            .map_err(|e| e != Refused::Never)
    }

    /// Lets go of a picture that [`Self::put_trim`] put on the GPU.
    pub fn let_go_picture(&mut self, textures: &mut TextureTable, id: TextureId) {
        self.cells
            .release(id, self.frame, |id| textures.destroy(id));
    }

    /// The default skins that looks were asked with since the last call and that are
    /// not there: bit `i` for [`default_path`]`(i)`.
    pub fn take_wanted_defaults(&mut self) -> u32 {
        self.wanted_defaults.take()
    }

    /// A resource reload changed the packs: the skins of profiles that name pictures of
    /// their own in the packs (a mannequin's `texture`, `cape`) are let go of and asked
    /// for again, read from the new packs (vanilla reads a `ClientAsset.ResourceTexture`
    /// through the resource manager, so a reload shows the new packs' picture).
    pub fn forget_patched(&mut self) {
        let patched = |s: &SkinSource| match s {
            SkinSource::Profile(p) => p.patch.body.is_some() || p.patch.cape.is_some(),
            SkinSource::Player { .. } => false,
        };
        let old = &mut self.old;
        self.entries.retain(|source, e| {
            if !patched(&source.0) {
                return true;
            }
            if let State::Kept { body, cape, .. } = &e.state {
                old.extend(body.iter().map(|b| b.0).chain(*cape));
            }
            false
        });
        self.invalidate_ptr_cache();
    }

    /// The skins wanted since the last call that nobody has been asked for.
    pub fn take_requests(&mut self) -> Vec<Arc<SkinSource>> {
        std::mem::take(&mut self.requests)
    }

    /// The answer to a request, or a better one to one that was answered.
    pub fn found(&mut self, source: &Arc<SkinSource>, skin: LoadedSkin) {
        // Not wanted any more: let go of.
        if let Some(e) = self.entries.get_mut(&Wanted(source.clone())) {
            if let State::Kept { body, cape, .. } = &e.state {
                self.old.extend(body.iter().map(|b| b.0).chain(*cape));
            }
            e.state = State::Found(Box::new(skin));
            e.cape_later = None;
            self.found = true;
        }
    }

    /// Puts what was found on the GPU (capped per frame to avoid multi-ms `vkCreateImage`
    /// bursts), and lets go of what has not been wanted for longest if there are too many.
    pub fn stage(&mut self, textures: &mut TextureTable, uploads: &mut UploadRing) {
        self.stage_in(&mut OnGpu { textures, uploads });
    }

    fn stage_in(&mut self, table: &mut impl Table) {
        const MAX_SKINS_PER_FRAME: usize = 8;
        if std::mem::take(&mut self.cells.wanted) {
            self.make_cells(table);
        }
        // A skin wanted now that waits for the budget's room.
        let mut waits = false;
        let mut changed = false;
        if self.found && self.frame >= self.held_until {
            let mut later = false;
            let mut staged = 0usize;
            let mut kept = if self.budgeted() {
                self.textures_kept()
            } else {
                0
            };
            let (budget, frame) = (self.budget, self.frame);
            let cells = &mut self.cells;
            // What takes textures of its own: the pictures that go in no cell.
            let own =
                |i: Option<&SkyImage>| usize::from(i.is_some_and(|i| Cells::fits(i).is_none()));
            let mut put = |cells: &mut Cells, i: Option<&SkyImage>| {
                let Some(i) = i else {
                    return Ok(None);
                };
                let made: Result<TextureId, Refused> = match Cells::fits(i) {
                    Some(half) => cells.put(table, i, half, frame),
                    None => table
                        .make(i.width, i.height, &i.rgba, Arrival::Background)
                        .map_err(Refused::from),
                };
                match made {
                    Ok(id) => Ok(Some(id)),
                    // Shown without it, as if it had not been found.
                    Err(Refused::Never) => Ok(None),
                    Err(e) => Err(e),
                }
            };
            for (source, e) in &mut self.entries {
                let needs = match &e.state {
                    State::Found(skin) => own(whole(&skin.body)) + own(whole(&skin.cape)),
                    _ if e.cape_later.is_some() => own(e.cape_later.as_deref()),
                    _ => continue,
                };
                if staged >= MAX_SKINS_PER_FRAME {
                    later = true;
                    break;
                }
                if kept + needs > budget {
                    waits |= e.used + 1 >= frame;
                    later = true;
                    continue;
                }
                // What finds no room is tried again by the next frame, and keeps none of
                // the others from theirs.
                let mut refused = None;
                if let State::Found(skin) = &mut e.state {
                    match put(cells, whole(&skin.body)) {
                        Ok(body) => {
                            e.cape_later = whole(&skin.cape)
                                .is_some()
                                .then(|| skin.cape.take().map(Box::new))
                                .flatten();
                            e.state = State::Kept {
                                body: body.zip(skin.body.as_ref().map(SkinAlpha::analyze)),
                                cape: None,
                                slim: skin.slim,
                                default: default_skin(skin.id.unwrap_or_else(|| source.0.id())),
                            };
                            changed = true;
                            staged += 1;
                            kept += needs;
                        }
                        Err(r) => refused = Some(r),
                    }
                }
                if refused.is_none()
                    && let State::Kept { cape, .. } = &mut e.state
                {
                    match put(cells, e.cape_later.as_deref()) {
                        Ok(id) => {
                            *cape = id;
                            e.cape_later = None;
                            changed = true;
                        }
                        Err(r) => refused = Some(r),
                    }
                }
                later |= refused.is_some();
                if refused == Some(Refused::Frame) {
                    break;
                }
            }
            self.found = later;
        }
        // One that waits takes the room of the one nobody has wanted for a while.
        if waits && let Some(unwanted) = self.unwanted() {
            self.let_go_entry(&unwanted, table);
            changed = true;
        }
        for id in self.old.drain(..) {
            self.cells.release(id, self.frame, |id| table.destroy(id));
            changed = true;
        }
        while self.entries.len() > KEPT {
            changed = true;
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.used)
                .filter(|(_, e)| e.used < self.frame)
                .map(|(s, _)| Wanted(s.0.clone()));
            let Some(oldest) = oldest else {
                break;
            };
            self.let_go_entry(&oldest, table);
        }
        self.cells.trim(|page| table.destroy(page));
        // (Only then: everything drawn with a skin is laid out anew.)
        if changed {
            self.invalidate_ptr_cache();
        }
    }

    /// Forgets a skin, and lets go of its pictures.
    fn let_go_entry(&mut self, source: &Wanted, table: &mut impl Table) {
        if let Some(Entry {
            state: State::Kept { body, cape, .. },
            ..
        }) = self.entries.remove(source)
        {
            for id in body.map(|b| b.0).into_iter().chain(cape) {
                self.cells.release(id, self.frame, |id| table.destroy(id));
            }
        }
    }

    /// On a table of few slots a picture found every page full: the skins nobody has
    /// wanted for [`UNWANTED`] frames let go of their cells, and only if there are none (nor
    /// cells that rest) is another page made.
    fn make_cells(&mut self, table: &mut impl Table) {
        if !self.cells.resting.is_empty() {
            return;
        }
        let unwanted: Vec<Wanted> = self
            .entries
            .iter()
            .filter(|(_, e)| {
                e.used + UNWANTED <= self.frame
                    && matches!(e.state, State::Kept { body, cape, .. }
                        if body.is_some_and(|b| b.0.is_cell()) || cape.is_some_and(TextureId::is_cell))
            })
            .map(|(s, _)| Wanted(s.0.clone()))
            .collect();
        for source in &unwanted {
            self.let_go_entry(source, table);
        }
        self.cells.grow = unwanted.is_empty();
        if !unwanted.is_empty() {
            self.invalidate_ptr_cache();
        }
    }

    /// What to draw `source` with now; `None` before the default skins are there.
    pub fn look(&mut self, source: &Arc<SkinSource>, textures: &TextureTable) -> Option<Look> {
        self.look_by(source, |id| textures.is_ready(id))
            .map(|(l, _)| l)
    }

    /// Like [`Self::look`], also reporting whether the returned `Look` is settled and
    /// cacheable by pointer until [`Self::revision`] changes (while [`Self::is_under_cap`]).
    pub fn look_cacheable(
        &mut self,
        source: &Arc<SkinSource>,
        textures: &TextureTable,
    ) -> Option<(Look, bool)> {
        self.look_by(source, |id| textures.is_ready(id))
    }

    fn look_by(
        &mut self,
        source: &Arc<SkinSource>,
        mut ready: impl FnMut(TextureId) -> bool,
    ) -> Option<(Look, bool)> {
        let ptr = Arc::as_ptr(source) as usize;
        // Fast path when well within the LRU cap: pointer hit avoids hashing/comparing
        // SkinSource URLs and properties for every visible player each frame.
        if self.entries.len() <= KEPT
            && !self.budgeted()
            && let Some((_, look)) = self.ptr_cache.get(&ptr)
        {
            return Some((*look, true));
        }
        if let Some(e) = self.entries.get_mut(WantedRef::from_ref(source)) {
            e.used = self.frame;
            let cape_later = e.cape_later.is_some();
            if let State::Kept {
                body,
                cape,
                slim,
                default,
            } = e.state
            {
                // One that is on its way shows the default until it has arrived: its
                // texture, and its own picture in it if it is a cell of a page.
                let (cells, frame) = (&self.cells, self.frame);
                let mut ready = |id: TextureId| ready(id) && cells.arrived(id, frame);
                if body.is_none_or(|(id, _)| ready(id)) {
                    let (body, alpha) = match body {
                        Some(b) => b,
                        None => self.default(default, &mut ready)?,
                    };
                    let slim = slim.unwrap_or(is_slim(default));
                    let v = usize::from(slim);
                    let cape_ready = cape.filter(|id| ready(*id));
                    let look = Look {
                        body,
                        cape: cape_ready,
                        slim,
                        blended: alpha.blended,
                        visible_layers: alpha.visible_layers[v],
                        opaque_inners: alpha.opaque_inners[v],
                    };
                    // Cache once every texture of this skin (body and optional cape) has arrived.
                    let settled =
                        !cape_later && (cape.is_none() || cape_ready.is_some()) && !self.budgeted();
                    if settled {
                        if self.ptr_cache.len() >= KEPT {
                            self.ptr_cache.clear();
                        }
                        self.ptr_cache.insert(ptr, (Arc::clone(source), look));
                    }
                    return Some((look, settled && self.entries.len() <= KEPT));
                }
            }
        } else {
            self.requests.push(source.clone());
            self.entries.insert(
                Wanted(source.clone()),
                Entry {
                    state: State::Asked,
                    cape_later: None,
                    used: self.frame,
                },
            );
        }
        let index = default_skin(source.id());
        let (body, alpha) = self.default(index, &mut ready)?;
        let slim = is_slim(index);
        let v = usize::from(slim);
        Some((
            Look {
                body,
                cape: None,
                slim,
                blended: alpha.blended,
                visible_layers: alpha.visible_layers[v],
                opaque_inners: alpha.opaque_inners[v],
            },
            false,
        ))
    }

    fn default(
        &self,
        index: usize,
        ready: &mut impl FnMut(TextureId) -> bool,
    ) -> Option<(TextureId, SkinAlpha)> {
        if self.defaults[index].is_none() {
            self.wanted_defaults
                .set(self.wanted_defaults.get() | 1 << index);
        }
        self.defaults[index].filter(|(id, _)| ready(*id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(id: u128) -> Arc<SkinSource> {
        Arc::new(SkinSource::Player { id, textures: None })
    }

    fn skins() -> Skins {
        Skins::new([Some((TextureId::MISSING, SkinAlpha::CONSERVATIVE)); DEFAULT_SKINS])
    }

    #[test]
    fn the_default_skins_are_in_the_games_order() {
        assert_eq!(default_path(0), "player/slim/alex");
        assert_eq!(default_path(6), "player/slim/steve");
        assert_eq!(default_path(9), "player/wide/alex");
        assert_eq!(default_path(17), "player/wide/zuri");
        assert!(is_slim(8) && !is_slim(9));
    }

    #[test]
    fn sources_with_the_same_id_and_name_are_told_apart() {
        use ruthenium_protocol::packets::Property;
        use ruthenium_protocol::profile::ResolvableProfile;
        let profile = |value: &str| {
            Arc::new(SkinSource::Profile(ResolvableProfile {
                id: Some(7),
                name: Some("Seven".into()),
                properties: vec![Property {
                    name: "textures".into(),
                    value: value.into(),
                    signature: None,
                }],
                ..ResolvableProfile::default()
            }))
        };
        let mut s = skins();
        let ready = |_| true;
        let (a, b) = (profile("a"), profile("b"));
        s.look_by(&a, &ready);
        s.look_by(&b, &ready);
        // The same again, as another object: no other skin.
        s.look_by(&profile("a"), &ready);
        assert_eq!(s.take_requests(), [a.clone(), b.clone()]);
        // Each answer goes to its own.
        s.found(
            &b,
            LoadedSkin {
                slim: Some(true),
                ..LoadedSkin::default()
            },
        );
        assert!(matches!(s.entries[&Wanted(a)].state, State::Asked));
        assert!(matches!(s.entries[&Wanted(b)].state, State::Found(_)));
    }

    #[test]
    fn a_skin_is_asked_for_once_and_shows_its_default() {
        let mut s = skins();
        let ready = |_| true;
        let (look, _) = s.look_by(&source(9), &ready).unwrap();
        assert!(!look.slim && look.cape.is_none() && !look.blended);
        assert!(s.look_by(&source(8), &ready).unwrap().0.slim);
        s.look_by(&source(9), &ready);
        assert_eq!(s.take_requests(), [source(9), source(8)]);
        assert!(s.take_requests().is_empty());
        // Without the defaults' pictures there is nothing to draw.
        assert!(s.look_by(&source(9), &|_| false).is_none());
    }

    /// On the fixed texture table no default skin is made before one is worn.
    #[test]
    fn a_default_skin_that_is_not_there_is_asked_for() {
        let mut s = Skins::new([None; DEFAULT_SKINS]);
        let ready = |_| true;
        assert!(s.look_by(&source(9), &ready).is_none());
        let index = default_skin(source(9).id());
        assert_eq!(s.take_wanted_defaults(), 1 << index);
        assert_eq!(s.take_wanted_defaults(), 0);
        let before = s.revision();
        s.set_default(index, TextureId::MISSING, SkinAlpha::CONSERVATIVE);
        assert_ne!(s.revision(), before);
        assert!(s.look_by(&source(9), &ready).is_some());
        // One that is there, ready or not, is not asked for.
        assert!(s.look_by(&source(9), &|_| false).is_none());
        assert_eq!(s.take_wanted_defaults(), 0);
    }

    #[test]
    fn what_was_found_is_shown_once_it_has_arrived() {
        let mut s = skins();
        s.look_by(&source(9), &|_| true);
        let kept = |slim, default| State::Kept {
            body: Some((
                TextureId::MISSING,
                SkinAlpha {
                    blended: true,
                    ..SkinAlpha::CONSERVATIVE
                },
            )),
            cape: Some(TextureId::MISSING),
            slim,
            default,
        };
        s.entries.get_mut(&Wanted(source(9))).unwrap().state = kept(Some(true), 9);
        let (look, _) = s.look_by(&source(9), &|_| true).unwrap();
        assert!(look.slim && look.blended && look.cape.is_some());
        s.entries.get_mut(&Wanted(source(9))).unwrap().state = kept(None, 3);
        assert!(s.look_by(&source(9), &|_| true).unwrap().0.slim);
        // On its way: the default until it has arrived.
        let asked = std::cell::Cell::new(0);
        let later = |_| asked.replace(asked.get() + 1) > 0;
        let (look, _) = s.look_by(&source(9), &later).unwrap();
        assert!(look.cape.is_none() && !look.blended);
        // A better answer takes the place of what was shown.
        s.found(&source(9), LoadedSkin::default());
        assert_eq!(s.old, [TextureId::MISSING; 2]);
        assert!(std::mem::take(&mut s.found));
        // Nothing asked for twice.
        assert_eq!(s.take_requests().len(), 1);
        // An answer nobody waits for is dropped.
        s.found(&source(77), LoadedSkin::default());
        assert!(!s.found && !s.entries.contains_key(&Wanted(source(77))));
    }

    /// With a budget of textures every look counts, and the skin not wanted for longest
    /// is the one that makes room, once that is a while.
    #[test]
    fn with_a_budget_the_skin_unwanted_for_longest_makes_room() {
        let mut s = skins();
        let ready = |_| true;
        let kept = |cape: bool| State::Kept {
            body: Some((TextureId::MISSING, SkinAlpha::CONSERVATIVE)),
            cape: cape.then_some(TextureId::MISSING),
            slim: None,
            default: 0,
        };
        for (id, cape) in [(1, true), (2, false), (3, false)] {
            s.look_by(&source(id), &ready);
            s.entries.get_mut(&Wanted(source(id))).unwrap().state = kept(cape);
        }
        assert_eq!(s.textures_kept(), 4);
        // Without a budget a settled look may be cached, and is answered by pointer.
        let one = source(1);
        assert!(s.look_by(&one, &ready).unwrap().1);
        s.set_budget(4);
        for _ in 0..UNWANTED {
            s.begin();
            // Looked at through the same pointer: counted all the same.
            assert!(!s.look_by(&one, &ready).unwrap().1);
            s.look_by(&source(3), &ready);
            assert!(s.unwanted().is_none() || s.frame == UNWANTED);
        }
        assert_eq!(s.unwanted(), Some(Wanted(source(2))));
        // One still asked for has no textures to give.
        s.look_by(&source(4), &ready);
        s.frame += 2 * UNWANTED;
        s.entries.get_mut(&Wanted(source(2))).unwrap().used = s.frame;
        assert_eq!(s.unwanted(), Some(Wanted(source(1))));
    }

    /// After a reload, profiles with pictures of their own in the packs are asked for
    /// again (their old textures destroyed); players' skins stay.
    #[test]
    fn a_reload_asks_again_for_the_packs_own_pictures() {
        let patched = |body: Option<&str>, cape: Option<&str>| {
            let mut p = ruthenium_protocol::profile::ResolvableProfile::default();
            p.patch.body = body.map(str::to_owned);
            p.patch.cape = cape.map(str::to_owned);
            Arc::new(SkinSource::Profile(p))
        };
        let npc = patched(Some("custom:entity/npc"), None);
        let caped = patched(None, Some("custom:entity/cape"));
        let plain = patched(None, None);
        let mut s = skins();
        for src in [&source(1), &npc, &caped, &plain] {
            s.look_by(src, &|_| true);
            s.entries.get_mut(&Wanted(src.clone())).unwrap().state = State::Kept {
                body: Some((TextureId::MISSING, SkinAlpha::CONSERVATIVE)),
                cape: None,
                slim: None,
                default: 0,
            };
        }
        s.take_requests();
        s.forget_patched();
        assert_eq!(s.old.len(), 2, "the patched ones' textures go");
        assert!(
            s.entries.contains_key(&Wanted(source(1)))
                && s.entries.contains_key(&Wanted(plain.clone()))
        );
        assert!(
            !s.entries.contains_key(&Wanted(npc.clone()))
                && !s.entries.contains_key(&Wanted(caped.clone()))
        );
        s.look_by(&npc, &|_| true);
        assert_eq!(s.take_requests(), [npc]);
    }

    /// A skin and a cape go in a cell of a page, a cape in half of one; a cell let go
    /// of rests before it is taken again, and its picture is drawn from the frame after
    /// the one it was staged in.
    #[test]
    fn skins_and_capes_are_cells_of_a_page() {
        let image = |width, height| SkyImage {
            width,
            height,
            rgba: Vec::new(),
        };
        assert_eq!(Cells::fits(&image(64, 64)), Some(false));
        assert_eq!(Cells::fits(&image(64, 32)), Some(true));
        assert_eq!(Cells::fits(&image(128, 128)), None);
        assert_eq!(Cells::fits(&image(32, 64)), None);
        let page = TextureId::MISSING;
        let mut cells = Cells {
            pages: vec![CellPage {
                texture: page,
                taken: 0b111,
                staged: [0; PAGE_CELLS],
            }],
            ..Cells::default()
        };
        cells.pages[0].staged[1] = 40;
        let one = page.cell(1, false);
        assert!(!cells.arrived(one, 40) && cells.arrived(one, 41));
        // What is no cell has nothing to wait for here.
        assert!(cells.arrived(page, 0));
        // Let go of in frame 50: taken until it has rested.
        cells.resting.push((50 + RESTS, one));
        cells.wake(50 + RESTS - 1);
        assert_eq!(cells.pages[0].taken, 0b111);
        cells.wake(50 + RESTS);
        assert_eq!(cells.pages[0].taken, 0b101);
        assert!(cells.resting.is_empty());
        // The next picture takes the first free cell.
        assert_eq!(cells.pages[0].taken.trailing_ones(), 1);
        // A cell's word: its page's slot, with where the cell is.
        let cape = page.cell(10, true);
        assert_eq!((cape.slot(), cape.page()), (0, page));
        assert_eq!(cape.rect(), [0.25, 0.125, 0.125, 0.0625]);
        assert_eq!(one.rect(), [0.125, 0.0, 0.125, 0.125]);
        assert_eq!(page.rect(), [0.0, 0.0, 1.0, 1.0]);
    }

    /// A page that was just made has no cell taken yet, and stays when the others are
    /// full: the next picture goes in it. (Destroyed, it was made again by every frame,
    /// once a 65th picture was wanted: the table filled with pages waiting to go, and
    /// their megabyte of zeroes each held every other upload back.)
    #[test]
    fn the_page_the_next_picture_goes_in_stays() {
        let page = |taken: u64| CellPage {
            texture: TextureId::MISSING,
            taken,
            staged: [0; PAGE_CELLS],
        };
        let trimmed = |pages: &[u64], used: u64| {
            let mut cells = Cells {
                pages: pages.iter().map(|&t| page(t)).collect(),
                used,
                ..Cells::default()
            };
            let mut destroyed = 0;
            cells.trim(|_| destroyed += 1);
            let left: Vec<u64> = cells.pages.iter().map(|p| p.taken).collect();
            (left, destroyed)
        };
        let all = u64::MAX;
        // The only page, empty: kept.
        assert_eq!(trimmed(&[0], all), (vec![0], 0));
        // A full page and the new one after it: both kept.
        assert_eq!(trimmed(&[all, 0], all), (vec![all, 0], 0));
        assert_eq!(trimmed(&[all, all, 0], all), (vec![all, all, 0], 0));
        // Room in an earlier page: the empty ones go.
        assert_eq!(trimmed(&[0b1, 0], all), (vec![0b1], 1));
        assert_eq!(trimmed(&[all, 0b1, 0, 0], all), (vec![all, 0b1], 2));
        // Two empty ones and no room elsewhere: one is enough.
        assert_eq!(trimmed(&[all, 0, 0], all), (vec![all, 0], 1));
        assert_eq!(trimmed(&[0, all, 0], all), (vec![0, all], 1));
        // With fewer cells in use a page is full sooner.
        assert_eq!(trimmed(&[0b11, 0], 0b11), (vec![0b11, 0], 0));
        assert_eq!(trimmed(&[0b01, 0], 0b11), (vec![0b01], 1));
        assert!(page(0b11).room(all) && !page(0b11).room(0b11) && !page(all).room(all));
        assert_eq!(page(0b101).free_cell(all), 1);
        assert_eq!(page(0b01).free_cell(0b11), 1);
        assert_eq!(page(0).free_cell(all), 0);
        let mut s = skins();
        for (cells, used) in [
            (0, 1),
            (1, 1),
            (4, 0b1111),
            (63, all >> 1),
            (64, all),
            (99, all),
        ] {
            s.set_page_cells(cells);
            assert_eq!(s.cells.used, used, "{cells}");
        }
    }

    /// picture.glsl reads a cell's word as [`TextureId::cell`] writes it.
    #[test]
    fn the_stages_read_a_cells_word_as_it_is_written() {
        let glsl = include_str!("../../../ruthenium-shaders/glsl/include/picture.glsl");
        for line in [
            "const uint PICTURE_SLOT = 0x003FFFFFu;",
            "const uint PICTURE_HALF = 0x00400000u;",
            "const uint PICTURE_CELL = 0x80000000u;",
            "uint cell = (picture >> 23u) & 0xFFu;",
            "return (vec2(float(cell & 7u), float(cell >> 3u)) + vec2(uv.x, uv.y * tall)) * 0.125;",
        ] {
            assert!(glsl.contains(line), "{line}");
        }
        assert_eq!(TextureId::PAGE_CELLS, 8);
        let cell = TextureId::MISSING.cell(10, true);
        assert_eq!(cell.index(), 0x8000_0000 | 0x0040_0000 | 10 << 23);
        assert_eq!(
            TextureId::MISSING.cell(63, false).index(),
            0x8000_0000 | 63 << 23
        );
        assert_eq!(TextureId::MISSING.cell(63, false).cell_number(), Some(63));
        assert!(!TextureId::MISSING.is_cell() && TextureId::MISSING.cell_number().is_none());
    }

    /// With a budget, only textures of their own count: cells take no slot each.
    #[test]
    fn cells_are_outside_the_budget() {
        let mut s = skins();
        let ready = |_| true;
        let page = TextureId::MISSING;
        for (id, body) in [(1, page.cell(0, false)), (2, page)] {
            s.look_by(&source(id), &ready);
            s.entries.get_mut(&Wanted(source(id))).unwrap().state = State::Kept {
                body: Some((body, SkinAlpha::CONSERVATIVE)),
                cape: Some(page.cell(3, true)),
                slim: None,
                default: 0,
            };
        }
        assert_eq!(s.textures_kept(), 1);
        s.frame += UNWANTED;
        assert_eq!(s.unwanted(), Some(Wanted(source(2))));
    }

    /// A texture table for the tests: `slots` textures at most, each ready from the frame
    /// after the one it was made in.
    struct Slots {
        slots: usize,
        live: Vec<TextureId>,
        fresh: Vec<TextureId>,
        /// Textures and cells made so far.
        made: u32,
        written: u32,
    }

    impl Slots {
        fn new(slots: usize) -> Slots {
            Slots {
                slots,
                live: Vec::new(),
                fresh: Vec::new(),
                made: 0,
                written: 0,
            }
        }
    }

    impl Table for Slots {
        fn make(&mut self, w: u32, h: u32, rgba: &[u8], _: Arrival) -> Result<TextureId, Error> {
            assert_eq!(rgba.len(), (w * h * 4) as usize);
            if w > 1024 {
                return Err(Error::Unsupported("too large".into()));
            }
            if self.live.len() == self.slots {
                return Err(Error::TextureTableFull {
                    capacity: self.slots as u32,
                    retiring: 0,
                });
            }
            self.made += 1;
            let id = TextureId::of_slot(self.made);
            self.live.push(id);
            self.fresh.push(id);
            Ok(id)
        }

        fn is_ready(&self, id: TextureId) -> bool {
            assert!(self.live.contains(&id.page()), "{id:?} is not live");
            !self.fresh.contains(&id.page())
        }

        fn write(&mut self, id: TextureId, _: ImageRegion, _: &[u8]) -> Result<(), Error> {
            assert!(self.is_ready(id));
            self.written += 1;
            Ok(())
        }

        fn destroy(&mut self, id: TextureId) {
            let at = self.live.iter().position(|l| *l == id);
            self.live.swap_remove(at.expect("a live texture"));
        }
    }

    fn picture(width: u32, height: u32) -> Option<SkyImage> {
        Some(SkyImage {
            width,
            height,
            rgba: vec![255; (width * height * 4) as usize],
        })
    }

    /// A frame: what was found is staged, then every one of `wanted` is looked at. Which
    /// of them are shown in their own skin, and which with their cape.
    fn frame(s: &mut Skins, t: &mut Slots, wanted: &[u128]) -> (Vec<u128>, Vec<u128>) {
        s.stage_in(t);
        t.fresh.clear();
        s.begin();
        let (mut own, mut capes) = (Vec::new(), Vec::new());
        for &id in wanted {
            let (look, _) = s.look_by(&source(id), |_| true).unwrap();
            if look.body != TextureId::MISSING {
                own.push(id);
            }
            if look.cape.is_some() {
                capes.push(id);
            }
        }
        (own, capes)
    }

    fn find(s: &mut Skins, id: u128, body: Option<SkyImage>, cape: Option<SkyImage>) {
        s.look_by(&source(id), |_| true);
        let skin = LoadedSkin {
            body,
            cape,
            ..LoadedSkin::default()
        };
        s.found(&source(id), skin);
    }

    /// A skin whose picture finds no slot, or that the GPU does not take, keeps none of
    /// the others from the free cells of a page.
    #[test]
    fn a_skin_without_room_holds_up_no_other() {
        let mut s = skins();
        let mut t = Slots::new(1);
        find(&mut s, 1, picture(64, 64), None);
        frame(&mut s, &mut t, &[1]);
        assert_eq!(frame(&mut s, &mut t, &[1]).0, [1]);
        // Many with textures of their own, so that some come before the others whatever
        // the order they are kept in.
        for id in 10..30 {
            find(&mut s, id, picture(128, 128), None);
            find(&mut s, id + 100, picture(64, 64), None);
            find(&mut s, id + 200, picture(2048, 2048), None);
        }
        let small: Vec<u128> = (110..130).collect();
        for _ in 0..20 {
            frame(&mut s, &mut t, &small);
        }
        assert_eq!(frame(&mut s, &mut t, &small).0, small);
        assert!(s.waiting(), "the large ones wait for a slot");
        // The ones too large for the GPU are done with: shown as their default.
        let too_large = &s.entries[&Wanted(source(210))];
        assert!(matches!(too_large.state, State::Kept { body: None, .. }));
    }

    /// While a skin waits, nothing drawn with the others is laid out anew.
    #[test]
    fn a_waiting_skin_changes_nothing() {
        let mut s = skins();
        let mut t = Slots::new(1);
        find(&mut s, 1, picture(64, 64), None);
        frame(&mut s, &mut t, &[1]);
        find(&mut s, 2, picture(128, 128), None);
        for _ in 0..4 {
            frame(&mut s, &mut t, &[1, 2]);
        }
        let (rev, written) = (s.revision(), t.written);
        for _ in 0..50 {
            assert_eq!(frame(&mut s, &mut t, &[1, 2]).0, [1]);
        }
        assert_eq!((s.revision(), t.written), (rev, written));
        // A better answer does, as its old picture goes.
        s.found(&source(1), LoadedSkin::default());
        frame(&mut s, &mut t, &[1]);
        assert_ne!(s.revision(), rev);
    }

    /// What is kept with a skin in it (the player list's faces) wants the skin no more: up
    /// to the cap it stays all the same, and past it the revision says that it went.
    #[test]
    fn a_settled_skin_goes_only_past_the_cap_and_says_so() {
        let mut s = skins();
        let mut t = Slots::new(8);
        find(&mut s, 1, picture(64, 64), None);
        assert!(!s.look_by(&source(1), |_| true).unwrap().1, "on its way");
        for _ in 0..2 {
            frame(&mut s, &mut t, &[1]);
        }
        let (look, settled) = s.look_by(&source(1), |_| true).unwrap();
        assert!(settled && look.body != TextureId::MISSING);
        let rev = s.revision();
        s.begin();
        for id in 2..=KEPT as u128 {
            s.look_by(&source(id), |_| true);
        }
        for _ in 0..2 * UNWANTED {
            frame(&mut s, &mut t, &[]);
        }
        assert!(s.is_under_cap());
        assert_eq!(s.revision(), rev);
        // One more than there may be: what is kept has to want its skins again.
        s.look_by(&source(KEPT as u128 + 1), |_| true);
        assert!(!s.is_under_cap());
        frame(&mut s, &mut t, &[]);
        assert!(!s.entries.contains_key(&Wanted(source(1))));
        assert_ne!(s.revision(), rev);
    }

    /// A skin with a cape for which there is one cell: the skin takes it and stays, and
    /// the cape follows once there is room.
    #[test]
    fn a_cape_without_room_comes_later() {
        let mut s = skins();
        s.set_page_cells(1);
        let mut t = Slots::new(1);
        find(&mut s, 1, picture(64, 64), picture(64, 32));
        frame(&mut s, &mut t, &[1]);
        for _ in 0..50 {
            assert_eq!(frame(&mut s, &mut t, &[1]), (vec![1], vec![]));
        }
        assert_eq!(t.written, 1);
        t.slots = 2;
        for _ in 0..3 {
            frame(&mut s, &mut t, &[1]);
        }
        assert_eq!(frame(&mut s, &mut t, &[1]), (vec![1], vec![1]));
        assert_eq!((t.written, t.made), (2, 2));
        let settled = s.look_by(&source(1), |_| true).unwrap().1;
        assert!(settled);
    }

    /// On a table of few slots the cells of skins nobody has wanted for a while are used
    /// before another page is made; with everyone in view another one is.
    #[test]
    fn unwanted_skins_give_their_cells_back() {
        let run = |few: bool| {
            let mut s = skins();
            s.set_page_cells(4);
            if few {
                s.set_budget(42);
            }
            let mut t = Slots::new(100);
            for lobby in 0..10u128 {
                let there: Vec<u128> = (lobby * 10..lobby * 10 + 4).collect();
                for &id in &there {
                    find(&mut s, id, picture(64, 64), None);
                }
                for _ in 0..UNWANTED + 30 {
                    frame(&mut s, &mut t, &there);
                }
                assert_eq!(frame(&mut s, &mut t, &there).0, there);
            }
            // All of a larger crowd are shown.
            let crowd: Vec<u128> = (1000..1010).collect();
            for &id in &crowd {
                find(&mut s, id, picture(64, 64), None);
            }
            let pages = s.pages();
            for _ in 0..UNWANTED + 60 {
                frame(&mut s, &mut t, &crowd);
            }
            assert_eq!(frame(&mut s, &mut t, &crowd).0, crowd);
            pages
        };
        assert_eq!(run(false), 10);
        assert!(run(true) <= 2);
    }

    #[test]
    fn seen_through_is_neither_clear_nor_whole() {
        let picture = |alpha: [u8; 2]| SkyImage {
            width: 2,
            height: 1,
            rgba: alpha.iter().flat_map(|a| [1, 2, 3, *a]).collect(),
        };
        assert!(!blended(&picture([0, 255])));
        assert!(!blended(&picture([25, 255])));
        assert!(blended(&picture([26, 255])) && blended(&picture([0, 254])));
    }

    #[test]
    fn skin_alpha_detects_blank_overlays_and_opaque_inners() {
        let mut rgba = vec![0u8; 64 * 64 * 4];
        let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize, a: u8| {
            for y in y0..y1 {
                for x in x0..x1 {
                    rgba[(y * 64 + x) * 4 + 3] = a;
                }
            }
        };
        // Fill head (0..32, 0..16) fully opaque and add one visible hat pixel at (40, 8).
        fill(0, 0, 32, 16, 255);
        fill(40, 8, 41, 9, 255);
        // Fill slim right_arm faces (top/bot 44..50 x 16..20, sides 40..54 x 20..32) opaque,
        // leaving columns 54..56 transparent so wide right_arm is NOT opaque while slim IS.
        fill(44, 16, 50, 20, 255);
        fill(40, 20, 54, 32, 255);
        let alpha = SkinAlpha::analyze(&SkyImage {
            width: 64,
            height: 64,
            rgba,
        });
        assert!(!alpha.blended);
        assert_eq!(alpha.visible_layers[0], avatar::part::HAT);
        assert_eq!(alpha.visible_layers[1], avatar::part::HAT);
        // Head (bit 1) opaque on both; right_arm (bit 3) opaque on slim only.
        assert_eq!(alpha.opaque_inners[0], 1 << 1);
        assert_eq!(alpha.opaque_inners[1], (1 << 1) | (1 << 3));
    }
}
