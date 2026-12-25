//! The shared texture table: one descriptor set, bound once per frame at set 0 of every
//! pipeline, holding every sampled texture (atlases, font pages, GUI textures) in one array
//! and a fixed set of samplers. Shaders index it with the [`TextureId`] and [`SamplerId`]
//! passed in push constants, so a draw never writes or binds a descriptor.
//!
//! - There is one copy of the set per frame in flight. A copy is written only at the start
//!   of its slot's frame, when the frame that last used it has finished and before
//!   anything of the new frame binds it. Ordinary descriptor sets allow exactly that, so
//!   the table is made of them wherever their limits hold it, and of update-after-bind
//!   sets only for a table larger than those limits ([`TextureTablePath`]). Shaders and
//!   contents are the same on both. A device without descriptor indexing gets the
//!   fixed table: ordinary sets again, read by shaders that know its size and index it
//!   with one value per draw ([`crate::fixed_table_spirv`]).
//! - The table has a fixed number of slots (`DeviceCaps::texture_slots`). When all are
//!   taken, creating a texture fails with [`Error::TextureTableFull`], which says whether
//!   destroyed textures are still on their way out: their slots come back once the
//!   frames that may sample them have finished, so the caller tries again later.
//! - Every slot not holding a ready texture shows [`TextureId::MISSING`], a magenta and
//!   black checkerboard, so a stale or unknown index never reads a dead descriptor.
//! - A texture becomes visible once its first upload is ready ([`Arrival`]): in the frame
//!   that records it, or, for background uploads on a transfer queue, in the first frame
//!   after that queue has finished it. A destroyed one is freed only after every frame that
//!   could still sample it, and its upload, have finished.
//! - Once visible, a texture can be rewritten in part ([`TextureTable::update`]: animated
//!   textures, atlas patches); a frame's updates are recorded before its passes, so the
//!   frame samples the new texels.
//! - A texture too large for one burst of the upload ring (the block atlas) streams in
//!   tiles ([`TextureTable::stream`]). Its image stays private until every tile has been
//!   copied; only then is it written into a frame's set. A visible texture can be replaced
//!   the same way ([`TextureTable::replace_streamed`]): the slot keeps showing the old
//!   image, whole, until the new generation is whole, and the old image is destroyed after
//!   the frames that may still sample it.

use std::fmt;
use std::sync::Arc;

use ash::vk;
use ash::vk::TaggedStructure;

use crate::device::{Gpu, TextureTablePath};
use crate::frame::MAX_FRAMES_IN_FLIGHT;
use crate::memory::{Image, texel_bytes};
use crate::upload::{
    ImageDst, ImageRegion, StreamHandle, StreamOutcome, StreamProgress, UploadError, UploadRing,
    UploadTicket,
};
use crate::users::{Completed, Users};
use crate::{Error, VkContext};

/// Mip levels a texture may have (a 32768² texture has 16).
pub const MAX_MIP_LEVELS: usize = 16;

/// Descriptor binding of the samplers in set 0 (`glsl/include/textures.glsl`).
const SAMPLER_BINDING: u32 = 0;
/// Descriptor binding of the texture array in set 0.
const TEXTURE_BINDING: u32 = 1;

/// Stages that can sample the table.
const STAGES: vk::ShaderStageFlags = vk::ShaderStageFlags::from_raw(
    vk::ShaderStageFlags::VERTEX.as_raw() | vk::ShaderStageFlags::FRAGMENT.as_raw(),
);

/// Descriptor writes made by one `vkUpdateDescriptorSets` call; longer lists go in several.
const WRITE_BATCH: usize = 256;

/// The most render targets the fixed table hides from the passes into them, per copy of
/// the set ([`Hiding`]): far more than the renderer makes (a backdrop, the HUD's layers,
/// the post effects' chains).
const MAX_HIDDEN_TARGETS: u32 = 64;

/// A table of fewer slots than this is short of them ([`TextureTable::few_slots`]): a world
/// that shares none takes about a hundred, and twice that while it is reloaded.
const ROOMY: u32 = 512;

fn few_slots(path: TextureTablePath, capacity: u32) -> bool {
    path == TextureTablePath::Fixed || capacity < ROOMY
}

/// Side of the missing texture, in texels, and its two colours (RGBA8).
const MISSING_SIZE: u32 = 16;
const MISSING_COLORS: [[u8; 4]; 2] = [[0xF8, 0x00, 0xF8, 0xFF], [0x00, 0x00, 0x00, 0xFF]];

/// A texture's index in the table, as shaders take it. It can also name one cell of a
/// texture that is a page of small pictures ([`TextureId::cell`]): many pictures behind
/// one slot, for the stages that read a picture's place from its word (`picture.glsl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureId(u32);

/// The bits of a picture's word, as `glsl/include/picture.glsl` reads them: the slot,
/// that only the upper half of the cell is the picture, the cell's number, and that it
/// is a cell at all.
const PICTURE_SLOT: u32 = 0x003F_FFFF;
const PICTURE_HALF: u32 = 0x0040_0000;
const PICTURE_CELL_SHIFT: u32 = 23;
const PICTURE_CELL: u32 = 0x8000_0000;
const _: () = assert!(crate::device::MAX_TEXTURE_SLOTS <= PICTURE_SLOT + 1);

impl TextureId {
    /// The texture in a slot, for tests of what keeps textures without a GPU: only a
    /// table's own ids name one of its textures.
    #[doc(hidden)]
    pub fn of_slot(slot: u32) -> TextureId {
        TextureId(slot & PICTURE_SLOT)
    }

    /// The checkerboard every unused slot shows; always present.
    pub const MISSING: TextureId = TextureId(0);
    /// A page of cells has this many of them across and down.
    pub const PAGE_CELLS: u32 = 8;

    /// The word shaders take. A cell's has more than its slot in it: only stages that
    /// read a picture through `picture.glsl` can be given one.
    pub fn index(self) -> u32 {
        self.0
    }

    /// The slot in the table: of the texture, or of the page a cell is in.
    pub fn slot(self) -> u32 {
        self.0 & PICTURE_SLOT
    }

    /// Cell `cell` of this texture, a page of [`Self::PAGE_CELLS`] cells across and
    /// down counted along its rows; `half`: the picture is the cell's upper half (its
    /// own height half its width). The table takes it wherever it takes the page's id,
    /// except to destroy it.
    pub fn cell(self, cell: u32, half: bool) -> TextureId {
        debug_assert!(!self.is_cell() && cell < Self::PAGE_CELLS * Self::PAGE_CELLS);
        let half = if half { PICTURE_HALF } else { 0 };
        TextureId(self.slot() | half | cell << PICTURE_CELL_SHIFT | PICTURE_CELL)
    }

    pub fn is_cell(self) -> bool {
        self.0 & PICTURE_CELL != 0
    }

    /// A cell's number in its page.
    pub fn cell_number(self) -> Option<u32> {
        self.is_cell()
            .then_some((self.0 >> PICTURE_CELL_SHIFT) & 0xFF)
    }

    /// The page a cell is in; a texture is its own.
    pub fn page(self) -> TextureId {
        TextureId(self.slot())
    }

    /// Where the picture is in its texture: `[u, v]` of its corner and its size, the
    /// whole of it (`[0, 0, 1, 1]`) unless it is a cell.
    pub fn rect(self) -> [f32; 4] {
        if !self.is_cell() {
            return [0.0, 0.0, 1.0, 1.0];
        }
        let cell = self.cell_number().unwrap_or(0);
        let side = 1.0 / Self::PAGE_CELLS as f32;
        let tall = if self.0 & PICTURE_HALF != 0 { 0.5 } else { 1.0 };
        [
            (cell % Self::PAGE_CELLS) as f32 * side,
            (cell / Self::PAGE_CELLS) as f32 * side,
            side,
            side * tall,
        ]
    }
}

/// The table's samplers, by index (`SAMPLER_*` in `glsl/include/textures.glsl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum SamplerId {
    /// Texel-exact, edges clamped: GUI sprites, font glyphs.
    NearestClamp,
    /// Texel-exact, tiling.
    NearestRepeat,
    /// Bilinear, edges clamped: scaled images such as the panorama.
    LinearClamp,
    /// Bilinear, tiling.
    LinearRepeat,
}

/// Number of samplers in the table.
pub const SAMPLER_COUNT: u32 = SamplerId::ALL.len() as u32;

impl SamplerId {
    pub const ALL: [SamplerId; 4] = [
        SamplerId::NearestClamp,
        SamplerId::NearestRepeat,
        SamplerId::LinearClamp,
        SamplerId::LinearRepeat,
    ];

    pub fn index(self) -> u32 {
        self as u32
    }

    /// The name of its index constant in `textures.glsl`.
    pub fn glsl_name(self) -> &'static str {
        match self {
            SamplerId::NearestClamp => "SAMPLER_NEAREST_CLAMP",
            SamplerId::NearestRepeat => "SAMPLER_NEAREST_REPEAT",
            SamplerId::LinearClamp => "SAMPLER_LINEAR_CLAMP",
            SamplerId::LinearRepeat => "SAMPLER_LINEAR_REPEAT",
        }
    }

    fn info(self) -> vk::SamplerCreateInfo<'static> {
        let (filter, mipmap) = match self {
            SamplerId::NearestClamp | SamplerId::NearestRepeat => {
                (vk::Filter::NEAREST, vk::SamplerMipmapMode::NEAREST)
            }
            SamplerId::LinearClamp | SamplerId::LinearRepeat => {
                (vk::Filter::LINEAR, vk::SamplerMipmapMode::LINEAR)
            }
        };
        let address = match self {
            SamplerId::NearestClamp | SamplerId::LinearClamp => {
                vk::SamplerAddressMode::CLAMP_TO_EDGE
            }
            SamplerId::NearestRepeat | SamplerId::LinearRepeat => vk::SamplerAddressMode::REPEAT,
        };
        vk::SamplerCreateInfo::default()
            .mag_filter(filter)
            .min_filter(filter)
            .mipmap_mode(mipmap)
            .address_mode_u(address)
            .address_mode_v(address)
            .address_mode_w(address)
            .max_lod(vk::LOD_CLAMP_NONE)
    }
}

/// When a texture's first upload has to be visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    /// In the next frame: the copy is recorded on the graphics queue, before the frame's
    /// passes (what the first frame draws, the missing texture).
    NextFrame,
    /// A frame or more later is fine (atlases behind a loading screen, skins): on a
    /// transfer queue if there is one. Check [`TextureTable::is_ready`] before drawing it;
    /// until then its slot shows the missing texture.
    Background,
}

/// What texture to create.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureDesc {
    pub width: u32,
    pub height: u32,
    pub mip_levels: u32,
    /// An uncompressed colour format (see `texel_bytes`); RGBA8 UNORM for game textures,
    /// which hold display-encoded colours like everything else Ruthenium draws.
    pub format: vk::Format,
}

impl TextureDesc {
    /// One RGBA8 level of `width` × `height`.
    pub fn rgba8(width: u32, height: u32) -> TextureDesc {
        TextureDesc {
            width,
            height,
            mip_levels: 1,
            format: vk::Format::R8G8B8A8_UNORM,
        }
    }

    fn extent(&self) -> vk::Extent2D {
        vk::Extent2D {
            width: self.width,
            height: self.height,
        }
    }

    /// Why the device can't hold this texture, if it can't.
    fn check(&self, max_dimension: u32) -> Result<(), String> {
        if texel_bytes(self.format).is_none() {
            return Err(format!("textures can't be {:?}", self.format));
        }
        if self.width == 0 || self.height == 0 {
            return Err("a texture can't be empty".into());
        }
        if self.width.max(self.height) > max_dimension {
            return Err(format!(
                "a {}x{} texture is larger than this GPU's limit of {max_dimension}",
                self.width, self.height
            ));
        }
        let full_chain = 32 - self.width.max(self.height).leading_zeros();
        if self.mip_levels == 0 || self.mip_levels > full_chain {
            return Err(format!(
                "a {}x{} texture can't have {} mip levels",
                self.width, self.height, self.mip_levels
            ));
        }
        Ok(())
    }
}

/// Where a texture's first upload is.
#[derive(Clone, Debug)]
enum State {
    /// Not staged yet.
    Empty,
    /// Staged; visible once the ticket is ready.
    Arriving(UploadTicket),
    /// Streaming in tiles; visible once the stream is published.
    Streaming(StreamHandle),
    /// Its slot shows it.
    Ready,
}

/// The next generation of a visible texture, streaming into an image of its own.
struct Replacement {
    image: Image,
    desc: TextureDesc,
    stream: StreamHandle,
}

struct Texture {
    image: Image,
    desc: TextureDesc,
    state: State,
    /// A render target ([`TextureTable::create_target`]): passes draw into it.
    target: bool,
    /// Which contents the slot shows: 0 for the first, one more with each replacement
    /// that was published.
    generation: u32,
    replacement: Option<Replacement>,
    /// The code that made it ([`TextureTable::census`]).
    made_at: &'static std::panic::Location<'static>,
}

/// On the fixed table, a second copy of a frame's set for the passes into one render
/// target: the same in every slot but the target's own, which shows the missing texture.
/// Without `descriptorBindingPartiallyBound` a draw uses every descriptor of a binding
/// its shaders declare, whether they read it or not, and none may be the image the pass
/// draws into.
struct Hiding {
    /// The target's slot.
    target: u32,
    set: vk::DescriptorSet,
}

/// An image nothing new refers to, kept until its last users have finished.
struct Retiring {
    users: Users,
    /// The slot to give back with it, unless a newer generation keeps the slot.
    slot: Option<u32>,
    image: Image,
}

/// The image of a cancelled stream, until the upload ring says which submission wrote it
/// last.
struct CancelledStream {
    stream: StreamHandle,
    slot: Option<u32>,
    image: Image,
}

/// Free indices of the table. Index 0 is the missing texture and never handed out.
#[derive(Debug)]
struct Slots {
    capacity: u32,
    /// Indices below this have been handed out at least once.
    next: u32,
    free: Vec<u32>,
}

impl Slots {
    fn new(capacity: u32) -> Slots {
        Slots {
            capacity,
            next: 1,
            free: Vec::new(),
        }
    }

    fn take(&mut self) -> Option<u32> {
        if let Some(i) = self.free.pop() {
            return Some(i);
        }
        (self.next < self.capacity).then(|| {
            self.next += 1;
            self.next - 1
        })
    }

    fn give_back(&mut self, i: u32) {
        debug_assert!(i != 0 && i < self.next && !self.free.contains(&i));
        self.free.push(i);
    }
}

/// How full the table is and has been.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureTableStats {
    /// Slots, including the missing texture's.
    pub capacity: u32,
    /// Textures that exist now, the missing texture included.
    pub live: u32,
    /// Destroyed textures whose slots are not free yet.
    pub retiring: u32,
    /// The most there have been of each, and of both together (slots taken at once).
    pub peak_live: u32,
    pub peak_retiring: u32,
    pub peak_taken: u32,
    /// Textures that could not be created because every slot was taken.
    pub refused: u64,
}

impl TextureTableStats {
    fn count(&mut self, live: i32, retiring: i32) {
        self.live = self.live.saturating_add_signed(live);
        self.retiring = self.retiring.saturating_add_signed(retiring);
        self.peak_live = self.peak_live.max(self.live);
        self.peak_retiring = self.peak_retiring.max(self.retiring);
        self.peak_taken = self.peak_taken.max(self.live + self.retiring);
    }
}

/// The shared texture table. See the module docs.
pub struct TextureTable {
    gpu: Arc<Gpu>,
    samplers: [vk::Sampler; SAMPLER_COUNT as usize],
    layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    sets: [vk::DescriptorSet; MAX_FRAMES_IN_FLIGHT],
    textures: Vec<Option<Texture>>,
    slots: Slots,
    /// Images of destroyed or replaced textures, freed once their users have finished.
    retiring: Vec<Retiring>,
    /// Textures whose first upload is staged but not ready, by index.
    arriving: Vec<u32>,
    /// Textures with a stream in flight (a first upload or a replacement), by index.
    streaming: Vec<u32>,
    /// Images whose stream was cancelled and that the upload ring has not let go yet.
    cancelled: Vec<CancelledStream>,
    /// Destroyed textures whose first upload is not ready yet: they retire once it is.
    orphans: Vec<(UploadTicket, u32, Image)>,
    /// Per set: (index, view) writes to make at the start of that set's next frame.
    pending: [Vec<(u32, vk::ImageView)>; MAX_FRAMES_IN_FLIGHT],
    /// Scratch for those writes, [`WRITE_BATCH`] at a time: the image infos, then the
    /// writes that point at them. Both are empty between calls.
    write_infos: Vec<vk::DescriptorImageInfo>,
    writes: Vec<vk::WriteDescriptorSet<'static>>,
    /// Per set: whether each slot shows a texture of its own (not the missing texture),
    /// as last written.
    shown: [Vec<bool>; MAX_FRAMES_IN_FLIGHT],
    /// Number of the last frame begun, and its set.
    frame: u64,
    set: usize,
    path: TextureTablePath,
    stats: TextureTableStats,
    /// The fixed table's: per set, its copies for the passes into the render targets it
    /// shows; sets of copies that are gone, to make others of; how many more the pool
    /// has room for; and whether running out of them was said.
    hiding: [Vec<Hiding>; MAX_FRAMES_IN_FLIGHT],
    spare_sets: Vec<vk::DescriptorSet>,
    hiding_room: u32,
    hiding_refused: bool,
    /// The fixed table's: render targets nothing was drawn into yet, whose images are in
    /// no layout. The next frame's encoder makes them readable before anything is
    /// drawn, because there every slot a set shows counts as used.
    fresh_targets: std::cell::RefCell<Vec<(u32, vk::Image)>>,
}

impl fmt::Debug for TextureTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextureTable")
            .field("path", &self.path)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

// SAFETY: Vulkan handles may be used from any thread; all mutation goes through &mut self.
// The pointers in `writes` are only alive inside `flush_writes`, which empties it.
unsafe impl Send for TextureTable {}

impl TextureTable {
    /// The two colours of the missing texture's checkerboard (RGBA), top left first.
    pub const MISSING_COLORS: [[u8; 4]; 2] = MISSING_COLORS;

    /// Creates the table with the slots and the kind of descriptor set chosen for the
    /// device (`DeviceCaps::texture_slots`, `DeviceCaps::texture_table`) and stages the
    /// missing texture into `upload`, so it is ready in the first frame.
    pub fn new(gpu: Arc<Gpu>, upload: &mut UploadRing) -> Result<TextureTable, Error> {
        let capacity = gpu.caps().texture_slots;
        let path = gpu.caps().texture_table;
        let mut t = TextureTable {
            samplers: [vk::Sampler::null(); SAMPLER_COUNT as usize],
            layout: vk::DescriptorSetLayout::null(),
            pool: vk::DescriptorPool::null(),
            sets: [vk::DescriptorSet::null(); MAX_FRAMES_IN_FLIGHT],
            textures: Vec::with_capacity(256),
            slots: Slots::new(capacity),
            retiring: Vec::new(),
            arriving: Vec::new(),
            streaming: Vec::new(),
            cancelled: Vec::new(),
            orphans: Vec::new(),
            pending: std::array::from_fn(|_| Vec::new()),
            write_infos: Vec::with_capacity(WRITE_BATCH),
            writes: Vec::with_capacity(WRITE_BATCH),
            shown: std::array::from_fn(|_| vec![false; capacity as usize]),
            frame: 0,
            set: 0,
            path,
            stats: TextureTableStats {
                capacity,
                ..TextureTableStats::default()
            },
            hiding: std::array::from_fn(|_| Vec::new()),
            spare_sets: Vec::new(),
            hiding_room: 0,
            hiding_refused: false,
            fresh_targets: std::cell::RefCell::new(Vec::new()),
            gpu,
        };
        // Drop destroys whatever was created if a step fails.
        t.create_descriptors(capacity)?;
        let missing = t.create_texture(
            TextureDesc::rgba8(MISSING_SIZE, MISSING_SIZE),
            std::panic::Location::caller(),
        )?;
        t.textures.push(Some(missing));
        t.stats.count(1, 0);
        let pixels = missing_pixels();
        t.upload(upload, TextureId::MISSING, &[&pixels], Arrival::NextFrame)?;
        // Every slot starts on the missing texture (written directly: no set is in use).
        let view = t.textures[0]
            .as_ref()
            .map(|m| m.image.view)
            .expect("missing texture");
        let infos = vec![
            vk::DescriptorImageInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            capacity as usize
        ];
        let writes = t.sets.map(|set| {
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(TEXTURE_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&infos)
        });
        // SAFETY: live sets that no command buffer uses yet; the view is live.
        unsafe { t.gpu.device.update_descriptor_sets(&writes, &[]) };
        for p in &mut t.pending {
            p.clear();
        }
        Ok(t)
    }

    fn create_descriptors(&mut self, capacity: u32) -> Result<(), Error> {
        let d = &self.gpu.device;
        for (i, s) in SamplerId::ALL.iter().enumerate() {
            // SAFETY: plain object creation; destroyed in Drop.
            self.samplers[i] =
                unsafe { d.create_sampler(&s.info(), None) }.ctx("vkCreateSampler")?;
        }
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(SAMPLER_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(SAMPLER_COUNT)
                .stage_flags(STAGES)
                .immutable_samplers(&self.samplers),
            vk::DescriptorSetLayoutBinding::default()
                .binding(TEXTURE_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(capacity)
                .stage_flags(STAGES),
        ];
        // Partially bound, so the driver doesn't validate slots a draw doesn't touch.
        // Update-after-bind only for its higher descriptor limits: the binding, the layout
        // and the pool carry it together, or none of them does. The fixed table has no
        // flag at all: its device may not know them, and every slot of a copy holds a
        // live view whenever the copy is bound (the missing texture's, if no other).
        let (texture_flags, layout_flags, pool_flags) = match self.path {
            TextureTablePath::Fixed => (
                vk::DescriptorBindingFlags::empty(),
                vk::DescriptorSetLayoutCreateFlags::empty(),
                vk::DescriptorPoolCreateFlags::empty(),
            ),
            TextureTablePath::Ordinary => (
                vk::DescriptorBindingFlags::PARTIALLY_BOUND,
                vk::DescriptorSetLayoutCreateFlags::empty(),
                vk::DescriptorPoolCreateFlags::empty(),
            ),
            TextureTablePath::UpdateAfterBind => (
                vk::DescriptorBindingFlags::PARTIALLY_BOUND
                    | vk::DescriptorBindingFlags::UPDATE_AFTER_BIND,
                vk::DescriptorSetLayoutCreateFlags::UPDATE_AFTER_BIND_POOL,
                vk::DescriptorPoolCreateFlags::UPDATE_AFTER_BIND,
            ),
        };
        let flags = [vk::DescriptorBindingFlags::empty(), texture_flags];
        let mut binding_flags =
            vk::DescriptorSetLayoutBindingFlagsCreateInfo::default().binding_flags(&flags);
        let mut info = vk::DescriptorSetLayoutCreateInfo::default()
            .flags(layout_flags)
            .bindings(&bindings);
        if !texture_flags.is_empty() {
            info = info.push(&mut binding_flags);
        }
        // SAFETY: plain object creation; destroyed in Drop.
        self.layout = unsafe { d.create_descriptor_set_layout(&info, None) }
            .ctx("vkCreateDescriptorSetLayout")?;

        // The fixed table's pool also holds the copies that hide a render target.
        let frames = MAX_FRAMES_IN_FLIGHT as u32;
        self.hiding_room = match self.path {
            TextureTablePath::Fixed => frames * MAX_HIDDEN_TARGETS.min(capacity - 1),
            TextureTablePath::Ordinary | TextureTablePath::UpdateAfterBind => 0,
        };
        let sets = frames + self.hiding_room;
        let sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLER,
                descriptor_count: SAMPLER_COUNT * sets,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLED_IMAGE,
                descriptor_count: capacity * sets,
            },
        ];
        let info = vk::DescriptorPoolCreateInfo::default()
            .flags(pool_flags)
            .max_sets(sets)
            .pool_sizes(&sizes);
        // SAFETY: plain object creation; destroyed in Drop.
        self.pool =
            unsafe { d.create_descriptor_pool(&info, None) }.ctx("vkCreateDescriptorPool")?;
        let layouts = [self.layout; MAX_FRAMES_IN_FLIGHT];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.pool)
            .set_layouts(&layouts);
        // SAFETY: the pool has room for exactly these sets; they are freed with it.
        let sets = unsafe { d.allocate_descriptor_sets(&info) }.ctx("vkAllocateDescriptorSets")?;
        self.sets.copy_from_slice(&sets);
        Ok(())
    }

    /// The layout of set 0, for the shared pipeline layout.
    pub fn layout(&self) -> vk::DescriptorSetLayout {
        self.layout
    }

    /// Number of slots, including the missing texture's.
    pub fn capacity(&self) -> u32 {
        self.slots.capacity
    }

    /// The table's part of the pipelines' interface, for the pipeline cache's name: its
    /// bindings, its size and kind (both are in the set layout), and every sampler.
    pub(crate) fn hash_interface(&self, h: &mut crate::pipeline::InterfaceHash) {
        h.u32(SAMPLER_BINDING)
            .u32(TEXTURE_BINDING)
            .u32(STAGES.as_raw())
            .u32(self.slots.capacity)
            .u32(match self.path {
                TextureTablePath::Ordinary => 0,
                TextureTablePath::UpdateAfterBind => 1,
                TextureTablePath::Fixed => 2,
            })
            .u32(SAMPLER_COUNT);
        for s in SamplerId::ALL {
            let i = s.info();
            h.u32(i.mag_filter.as_raw() as u32)
                .u32(i.min_filter.as_raw() as u32)
                .u32(i.mipmap_mode.as_raw() as u32)
                .u32(i.address_mode_u.as_raw() as u32)
                .u32(i.address_mode_v.as_raw() as u32)
                .u32(i.address_mode_w.as_raw() as u32)
                .u32(i.anisotropy_enable)
                .u32(i.max_anisotropy.to_bits())
                .u32(i.min_lod.to_bits())
                .u32(i.max_lod.to_bits());
        }
    }

    /// The largest width or height a texture can have on this GPU.
    pub fn max_dimension(&self) -> u32 {
        self.gpu.caps().max_image_dimension_2d
    }

    /// The kind of descriptor set the table is made of.
    pub fn path(&self) -> TextureTablePath {
        self.path
    }

    /// Whether the table's slots are few, whatever kind it is of: what can share a slot
    /// does then, and pictures are made only when they are drawn.
    pub fn few_slots(&self) -> bool {
        few_slots(self.path, self.capacity())
    }

    /// How full the table is and has been.
    pub fn stats(&self) -> TextureTableStats {
        self.stats
    }

    /// Slots a texture can be made in now.
    pub fn spare(&self) -> u32 {
        self.slots.capacity - (self.stats.live + self.stats.retiring).min(self.slots.capacity)
    }

    /// Whether slot `index` shows a texture of its own in the frame last begun, as that
    /// frame's copy of the set was written; if not (a free slot, a texture still arriving
    /// or created since, an index outside the table) it shows the missing texture. A
    /// texture destroyed during the frame is still shown in it.
    pub fn shows(&self, index: u32) -> bool {
        self.shown[self.set]
            .get(index as usize)
            .copied()
            .unwrap_or(false)
    }

    /// The live textures counted by the code that made them and their size, most first:
    /// what a full table is full of.
    pub fn census(&self) -> String {
        let mut by: std::collections::BTreeMap<(&str, u32, u32, u32), u32> = Default::default();
        for t in self.textures.iter().flatten() {
            let file = t.made_at.file();
            let file = file.rsplit_once("/src/").map_or(file, |(_, f)| f);
            *by.entry((file, t.made_at.line(), t.desc.width, t.desc.height))
                .or_default() += 1;
        }
        let mut by: Vec<_> = by.into_iter().collect();
        by.sort_by_key(|&(key, count)| (std::cmp::Reverse(count), key));
        by.iter()
            .map(|((file, line, w, h), count)| format!("{count} of {w}x{h} from {file}:{line}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// A free slot, or why there is none.
    fn take_slot(&mut self) -> Result<u32, Error> {
        match self.slots.take() {
            Some(i) => {
                if self.textures.len() <= i as usize {
                    self.textures.resize_with(i as usize + 1, || None);
                }
                self.stats.count(1, 0);
                Ok(i)
            }
            None => {
                if self.stats.refused == 0 {
                    eprintln!(
                        "[gpu] the texture table is full ({} slots, {} of them being freed): new textures wait for a slot",
                        self.slots.capacity, self.stats.retiring
                    );
                    eprintln!("[gpu] its textures by what made them: {}", self.census());
                }
                self.stats.refused += 1;
                Err(Error::TextureTableFull {
                    capacity: self.slots.capacity,
                    retiring: self.stats.retiring,
                })
            }
        }
    }

    fn create_texture(
        &self,
        desc: TextureDesc,
        made_at: &'static std::panic::Location<'static>,
    ) -> Result<Texture, Error> {
        desc.check(self.gpu.caps().max_image_dimension_2d)
            .map_err(Error::Unsupported)?;
        let image = Image::new_sampled(&self.gpu, desc.format, desc.extent(), desc.mip_levels)?;
        Ok(Texture {
            image,
            desc,
            state: State::Empty,
            target: false,
            generation: 0,
            replacement: None,
            made_at,
        })
    }

    /// Creates a texture. Until its contents are uploaded (`upload`), its slot shows the
    /// missing texture.
    ///
    /// With every slot taken this is [`Error::TextureTableFull`], and nothing was created.
    #[track_caller]
    pub fn create(&mut self, desc: TextureDesc) -> Result<TextureId, Error> {
        let made_at = std::panic::Location::caller();
        desc.check(self.gpu.caps().max_image_dimension_2d)
            .map_err(Error::Unsupported)?;
        // The slot first: a full table costs no image.
        let i = self.take_slot()?;
        match self.create_texture(desc, made_at) {
            Ok(texture) => {
                self.textures[i as usize] = Some(texture);
                Ok(TextureId(i))
            }
            Err(e) => {
                self.slots.give_back(i);
                self.stats.count(-1, 0);
                Err(e)
            }
        }
    }

    /// Creates a texture the renderer draws into (a render target) instead of uploading
    /// to: one mip level, undefined until its first pass
    /// ([`crate::Encoder::texture_pass`], which leaves it ready for sampling). Its slot
    /// shows it from the next frame begun, so draw into it before sampling it.
    #[track_caller]
    pub fn create_target(
        &mut self,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<TextureId, Error> {
        let made_at = std::panic::Location::caller();
        let desc = TextureDesc {
            width: extent.width,
            height: extent.height,
            mip_levels: 1,
            format,
        };
        desc.check(self.gpu.caps().max_image_dimension_2d)
            .map_err(Error::Unsupported)?;
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC;
        let i = self.take_slot()?;
        let image = match Image::new_2d(&self.gpu, format, extent, 1, usage) {
            Ok(image) => image,
            Err(e) => {
                self.slots.give_back(i);
                self.stats.count(-1, 0);
                return Err(e);
            }
        };
        let view = image.view;
        if self.path == TextureTablePath::Fixed {
            self.fresh_targets.get_mut().push((i, image.raw));
        }
        self.textures[i as usize] = Some(Texture {
            image,
            desc,
            state: State::Ready,
            target: true,
            generation: 0,
            replacement: None,
            made_at,
        });
        for p in &mut self.pending {
            p.push((i, view));
        }
        Ok(TextureId(i))
    }

    /// The image, view and description of a render target, for a pass into it.
    ///
    /// # Panics
    /// If `id` is not a live render target.
    pub(crate) fn target(&self, id: TextureId) -> (vk::Image, vk::ImageView, TextureDesc) {
        let t = self.live(id);
        assert!(t.target, "{id:?} is not a render target");
        // The pass gives it a layout, and contents that must stay.
        self.fresh_targets.borrow_mut().retain(|&(i, _)| i != id.0);
        (t.image.raw, t.image.view, t.desc)
    }

    /// The set to bind at set 0 for a pass of frame slot `slot` into the render target
    /// `target`: on the fixed table the copy that hides it, if the frame's set shows it;
    /// else the frame's set, as for every other pass.
    pub(crate) fn set_for_pass_into(&self, slot: usize, target: TextureId) -> vk::DescriptorSet {
        self.hiding[slot]
            .iter()
            .find(|h| h.target == target.0)
            .map_or(self.sets[slot], |h| h.set)
    }

    /// Records, on the fixed table, what makes the render targets nothing was drawn into
    /// yet readable (they read as whatever the driver left there, which no draw samples
    /// before a pass has drawn into them).
    ///
    /// # Safety
    /// `cmd` is recording a frame on the graphics queue, outside a render pass.
    pub(crate) unsafe fn lay_out_fresh_targets(&self, cmd: vk::CommandBuffer) {
        let mut fresh = self.fresh_targets.borrow_mut();
        if fresh.is_empty() {
            return;
        }
        let barriers: Vec<_> = fresh
            .drain(..)
            .map(|(_, image)| {
                vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::NONE)
                    .src_access_mask(vk::AccessFlags2::NONE)
                    .dst_stage_mask(
                        vk::PipelineStageFlags2::VERTEX_SHADER
                            | vk::PipelineStageFlags2::FRAGMENT_SHADER,
                    )
                    .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .image(image)
                    .subresource_range(crate::swapchain::COLOR_RANGE)
            })
            .collect();
        // SAFETY: the caller's; the images are live targets no pass has used, so nothing
        // else reads or writes them (a destroyed one left the list).
        unsafe {
            self.gpu.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&barriers),
            );
        }
    }

    /// Whether the texture's slot shows it in the frame last begun (and every later one).
    ///
    /// # Panics
    /// If `id` is not a live texture.
    pub fn is_ready(&self, id: TextureId) -> bool {
        matches!(self.live(id).state, State::Ready)
    }

    fn live(&self, id: TextureId) -> &Texture {
        self.textures
            .get(id.slot() as usize)
            .and_then(Option::as_ref)
            .unwrap_or_else(|| panic!("{id:?} is not a live texture"))
    }

    fn live_mut(&mut self, id: TextureId) -> &mut Texture {
        self.textures
            .get_mut(id.slot() as usize)
            .and_then(Option::as_mut)
            .unwrap_or_else(|| panic!("{id:?} is not a live texture"))
    }

    /// The image and description of a texture, for reading it back.
    pub(crate) fn image(&self, id: TextureId) -> (vk::Image, TextureDesc) {
        let t = self.live(id);
        (t.image.raw, t.desc)
    }

    /// Stages every mip level of the texture (`mips[0]` is level 0; tightly packed rows,
    /// top first) into `upload`. The first upload makes the texture visible when
    /// `arrival` says; later ones replace its contents in the next frame (`arrival` is
    /// then ignored). On `Err(Full)` nothing was staged: try again next frame; on
    /// `Err(NotReady)`, once the first upload has arrived.
    ///
    /// # Panics
    /// If `id` is not a live texture, or `mips` doesn't match its levels and sizes.
    pub fn upload(
        &mut self,
        upload: &mut UploadRing,
        id: TextureId,
        mips: &[&[u8]],
        arrival: Arrival,
    ) -> Result<(), UploadError> {
        let t = self.live_mut(id);
        assert_eq!(
            mips.len(),
            t.desc.mip_levels as usize,
            "mip levels of {id:?}"
        );
        let mut regions = [(ImageRegion::default(), &[][..]); MAX_MIP_LEVELS];
        for (level, data) in mips.iter().enumerate() {
            regions[level] = (ImageRegion::whole_mip(t.desc.extent(), level as u32), data);
        }
        let fresh = match t.state {
            State::Arriving(_) | State::Streaming(_) => return Err(UploadError::NotReady),
            State::Empty => true,
            State::Ready => false,
        };
        let dst = ImageDst {
            image: t.image.raw,
            format: t.desc.format,
            extent: t.desc.extent(),
            mip_levels: t.desc.mip_levels,
            fresh,
            background: arrival == Arrival::Background,
        };
        let ticket = upload.upload_image(&dst, &regions[..mips.len()])?;
        if fresh {
            t.state = State::Arriving(ticket);
            self.arriving.push(id.0);
        }
        Ok(())
    }

    /// Starts the first upload of a texture in tiles, for one too large to stage at once
    /// (`upload` answers [`UploadError::TooLarge`] for it): `mips` are its levels,
    /// level 0 first, which the upload ring keeps until they are staged. The slot shows
    /// the missing texture until every tile has been copied; check [`Self::is_ready`].
    /// On `Err(Full)` nothing was started (too many textures stream at once): try again
    /// in a later frame.
    ///
    /// # Panics
    /// If `id` is not a live texture without contents, or `mips` doesn't match its
    /// levels and sizes.
    pub fn stream(
        &mut self,
        upload: &mut UploadRing,
        id: TextureId,
        mips: Vec<Vec<u8>>,
    ) -> Result<(), UploadError> {
        let t = self.live_mut(id);
        assert!(
            matches!(t.state, State::Empty),
            "{id:?} already has contents"
        );
        let dst = ImageDst {
            image: t.image.raw,
            format: t.desc.format,
            extent: t.desc.extent(),
            mip_levels: t.desc.mip_levels,
            fresh: true,
            background: true,
        };
        t.state = State::Streaming(upload.begin_stream(&dst, mips)?);
        self.streaming.push(id.0);
        Ok(())
    }

    /// Starts replacing a visible texture's contents with a new generation, streamed in
    /// tiles into an image of its own (which may have another size, format or number of
    /// levels). The slot shows the old contents, whole, until the new ones are; from the
    /// frame that publishes them on, [`Self::generation`] is one higher, and the old
    /// image is destroyed once the frames that may sample it have finished. Updates
    /// ([`Self::update`]) made meanwhile go to the old contents.
    ///
    /// Errors leave the texture as it was: [`UploadError::NotReady`] if it is not
    /// visible yet or a replacement is already on its way, [`UploadError::Full`] if too
    /// many textures stream at once.
    ///
    /// # Panics
    /// If `id` is not a live texture or is a render target, or `mips` doesn't match
    /// `desc`.
    pub fn replace_streamed(
        &mut self,
        upload: &mut UploadRing,
        id: TextureId,
        desc: TextureDesc,
        mips: Vec<Vec<u8>>,
    ) -> Result<(), Error> {
        let t = self.live(id);
        assert!(!t.target, "{id:?} is a render target");
        if !matches!(t.state, State::Ready) || t.replacement.is_some() {
            return Err(Error::Upload(UploadError::NotReady));
        }
        let made_at = t.made_at;
        let next = self.create_texture(desc, made_at)?;
        let dst = ImageDst {
            image: next.image.raw,
            format: desc.format,
            extent: desc.extent(),
            mip_levels: desc.mip_levels,
            fresh: true,
            background: true,
        };
        match upload.begin_stream(&dst, mips) {
            Ok(stream) => {
                self.live_mut(id).replacement = Some(Replacement {
                    image: next.image,
                    desc,
                    stream,
                });
                self.streaming.push(id.0);
                Ok(())
            }
            Err(e) => {
                // SAFETY: nothing was staged for it and no descriptor refers to it.
                unsafe { next.image.destroy(&self.gpu) };
                Err(Error::Upload(e))
            }
        }
    }

    /// Gives up a replacement that is still streaming: the texture keeps its contents.
    /// Returns whether there was one.
    ///
    /// # Panics
    /// If `id` is not a live texture.
    pub fn cancel_replacement(&mut self, id: TextureId) -> bool {
        let Some(r) = self.live_mut(id).replacement.take() else {
            return false;
        };
        self.streaming.retain(|&i| i != id.0);
        r.stream.cancel();
        self.cancelled.push(CancelledStream {
            stream: r.stream,
            slot: None,
            image: r.image,
        });
        true
    }

    /// Which contents the texture's slot shows: 0 for the first, one more for each
    /// replacement published since.
    ///
    /// # Panics
    /// If `id` is not a live texture.
    pub fn generation(&self, id: TextureId) -> u32 {
        self.live(id).generation
    }

    /// The texture's stream, to follow it after the texture is destroyed: its
    /// replacement's if one is on its way, else its first upload's.
    ///
    /// # Panics
    /// If `id` is not a live texture.
    pub fn stream_of(&self, id: TextureId) -> Option<StreamHandle> {
        let t = self.live(id);
        match (&t.replacement, &t.state) {
            (Some(r), _) => Some(r.stream.clone()),
            (None, State::Streaming(stream)) => Some(stream.clone()),
            _ => None,
        }
    }

    /// How far the texture's stream has got: its replacement's if one is on its way,
    /// else its first upload's. `None` if nothing of it streams.
    ///
    /// # Panics
    /// If `id` is not a live texture.
    pub fn stream_progress(&self, id: TextureId) -> Option<StreamProgress> {
        let t = self.live(id);
        match (&t.replacement, &t.state) {
            (Some(r), _) => Some(r.stream.progress()),
            (None, State::Streaming(stream)) => Some(stream.progress()),
            _ => None,
        }
    }

    /// Stages rectangles of a visible texture (each region's texels tightly packed, rows
    /// top first): animation frames, atlas patches. The next frame samples the new texels;
    /// the rest of the texture keeps its contents. Either every region is staged or none
    /// is. On `Err(Full)` try again next frame; on `Err(NotReady)`, once
    /// [`Self::is_ready`].
    ///
    /// # Panics
    /// If `id` is not a live texture, or a region lies outside its mip level or its data
    /// is not exactly its size.
    pub fn update(
        &mut self,
        upload: &mut UploadRing,
        id: TextureId,
        regions: &[(ImageRegion, &[u8])],
    ) -> Result<(), UploadError> {
        let t = self.live(id);
        if !matches!(t.state, State::Ready) {
            return Err(UploadError::NotReady);
        }
        let dst = ImageDst {
            image: t.image.raw,
            format: t.desc.format,
            extent: t.desc.extent(),
            mip_levels: t.desc.mip_levels,
            fresh: false,
            background: false,
        };
        upload.upload_image(&dst, regions).map(|_| ())
    }

    /// Creates a texture and stages its contents.
    #[track_caller]
    pub fn create_with(
        &mut self,
        upload: &mut UploadRing,
        desc: TextureDesc,
        mips: &[&[u8]],
        arrival: Arrival,
    ) -> Result<TextureId, Error> {
        let id = self.create(desc)?;
        let staged = match self.upload(upload, id, mips, arrival) {
            // Larger than the ring holds at once: in tiles, from a copy the ring keeps
            // until they are staged. (Pass owned levels to `stream` to save the copy.)
            Err(UploadError::TooLarge) if arrival == Arrival::Background => {
                self.stream(upload, id, mips.iter().map(|m| m.to_vec()).collect())
            }
            staged => staged,
        };
        if let Err(e) = staged {
            self.destroy(id);
            return Err(Error::Upload(e));
        }
        Ok(id)
    }

    /// Removes a texture. Its slot shows the missing texture from the next frame of each
    /// set on; the image is destroyed, and the slot reused, once those frames have finished.
    ///
    /// # Panics
    /// If `id` is the missing texture or not a live texture.
    pub fn destroy(&mut self, id: TextureId) {
        assert!(id != TextureId::MISSING, "the missing texture stays");
        assert!(
            !id.is_cell(),
            "{id:?} is a cell: its page is what is destroyed"
        );
        let t = self.textures[id.0 as usize]
            .take()
            .unwrap_or_else(|| panic!("{id:?} is not a live texture"));
        self.streaming.retain(|&i| i != id.0);
        self.fresh_targets.get_mut().retain(|&(i, _)| i != id.0);
        self.stats.count(-1, 1);
        if let Some(r) = t.replacement {
            // The next generation goes with it: never shown.
            r.stream.cancel();
            self.cancelled.push(CancelledStream {
                stream: r.stream,
                slot: None,
                image: r.image,
            });
        }
        match t.state {
            State::Ready => {
                let missing = self.textures[0]
                    .as_ref()
                    .map(|m| m.image.view)
                    .expect("missing");
                for p in &mut self.pending {
                    p.push((id.0, missing));
                }
            }
            State::Arriving(ticket) => {
                // Its copies may not even be submitted yet: it retires once they are done.
                self.arriving.retain(|&i| i != id.0);
                self.orphans.push((ticket, id.0, t.image));
                return;
            }
            State::Streaming(stream) => {
                // The upload ring drops its staged tiles before it submits anything else,
                // and says which submission wrote the image last: it retires after that.
                stream.cancel();
                self.cancelled.push(CancelledStream {
                    stream,
                    slot: Some(id.0),
                    image: t.image,
                });
                return;
            }
            State::Empty => {}
        }
        // Frames up to self.frame may sample it or record its staged copies, and each set
        // drops it at its own next frame: after self.frame + MAX_FRAMES_IN_FLIGHT, all have.
        self.retiring.push(Retiring {
            users: Users::until_frame(self.frame + MAX_FRAMES_IN_FLIGHT as u64),
            slot: Some(id.0),
            image: t.image,
        });
    }

    /// Shows the textures whose first upload is ready, brings frame `frame`'s copy of the
    /// set (slot `slot`) up to date and frees textures no unfinished frame can use. Call it
    /// at the start of every frame, after `upload.record` for that frame and before
    /// recording anything that samples.
    pub fn begin_frame(&mut self, slot: usize, frame: u64, completed: u64, upload: &UploadRing) {
        profiling::scope!("texture_table");
        self.frame = frame;
        self.set = slot;
        let mut i = 0;
        while i < self.arriving.len() {
            let index = self.arriving[i];
            let t = self.textures[index as usize]
                .as_mut()
                .expect("arriving textures are live");
            match t.state {
                State::Arriving(ticket) if upload.is_ready(ticket) => {
                    t.state = State::Ready;
                    let view = t.image.view;
                    for p in &mut self.pending {
                        p.push((index, view));
                    }
                    self.arriving.swap_remove(i);
                }
                _ => i += 1,
            }
        }
        // Streams the upload ring has published: this frame acquired their image, whole
        // and in the layout shaders sample it in. Not before does a set get to hold it.
        let after_sets = Users::until_frame(frame + MAX_FRAMES_IN_FLIGHT as u64);
        let mut i = 0;
        while i < self.streaming.len() {
            let index = self.streaming[i];
            let t = self.textures[index as usize]
                .as_mut()
                .expect("streaming textures are live");
            let published = |s: &StreamHandle| s.progress().outcome == StreamOutcome::Published;
            let view = match (&t.state, &t.replacement) {
                (State::Streaming(stream), _) if published(stream) => {
                    t.state = State::Ready;
                    Some(t.image.view)
                }
                (State::Ready, Some(r)) if published(&r.stream) => {
                    let r = t.replacement.take().expect("matched above");
                    let old = std::mem::replace(&mut t.image, r.image);
                    t.desc = r.desc;
                    t.generation += 1;
                    // Frames up to this one, and the other set's next one, may still
                    // sample the old generation; the slot stays with the texture.
                    self.retiring.push(Retiring {
                        users: after_sets,
                        slot: None,
                        image: old,
                    });
                    Some(t.image.view)
                }
                _ => None,
            };
            match view {
                Some(view) => {
                    for p in &mut self.pending {
                        p.push((index, view));
                    }
                    self.streaming.swap_remove(i);
                }
                None => i += 1,
            }
        }
        let mut i = 0;
        while i < self.cancelled.len() {
            let users = match self.cancelled[i].stream.progress().outcome {
                // The ring has not acted on the cancellation yet.
                StreamOutcome::Streaming => {
                    i += 1;
                    continue;
                }
                // Never samplable: only the submissions that wrote it hold it.
                StreamOutcome::Cancelled(users) => users,
                // Published in the frame it was cancelled in, before the ring saw the
                // cancellation: a frame up to this one acquired it; no set shows it.
                StreamOutcome::Published => after_sets,
            };
            let c = self.cancelled.swap_remove(i);
            self.retiring.push(Retiring {
                users,
                slot: c.slot,
                image: c.image,
            });
        }
        let mut i = 0;
        while i < self.orphans.len() {
            if upload.is_ready(self.orphans[i].0) {
                // Its copies were recorded or acquired by this frame at the latest.
                let (_, index, image) = self.orphans.swap_remove(i);
                self.retiring.push(Retiring {
                    users: after_sets,
                    slot: Some(index),
                    image,
                });
            } else {
                i += 1;
            }
        }
        self.flush_writes(slot);
        let completed = Completed {
            frame: completed,
            ..upload.completed()
        };
        let mut i = 0;
        while i < self.retiring.len() {
            if self.retiring[i].users.done(&completed) {
                let r = self.retiring.swap_remove(i);
                // SAFETY: every frame that could sample it and every submission that
                // wrote it have finished, and both sets were rewritten to another image
                // in frames that came before.
                unsafe { r.image.destroy(&self.gpu) };
                if let Some(index) = r.slot {
                    self.slots.give_back(index);
                    self.stats.count(0, -1);
                }
            } else {
                i += 1;
            }
        }
    }

    /// Makes the writes pending for `slot`'s copy of the set, in order (a slot may be
    /// written twice: shown, then back to the missing texture), [`WRITE_BATCH`] at a time
    /// through the table's scratch. Nothing to do in a steady frame: writes are pending
    /// only when textures come or go.
    fn flush_writes(&mut self, slot: usize) {
        if self.pending[slot].is_empty() {
            return;
        }
        let set = self.sets[slot];
        let missing = self.textures[0].as_ref().map(|m| m.image.view);
        for batch in self.pending[slot].chunks(WRITE_BATCH) {
            for &(index, view) in batch {
                self.shown[slot][index as usize] = Some(view) != missing;
            }
            // Every info first: the writes point into this storage, which must not move
            // (it never grows past the capacity it was created with).
            self.write_infos.extend(batch.iter().map(|&(_, view)| {
                vk::DescriptorImageInfo::default()
                    .image_view(view)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            }));
            self.writes.extend(
                batch
                    .iter()
                    .zip(&self.write_infos)
                    .map(|(&(index, _), info)| {
                        let mut write = vk::WriteDescriptorSet::default()
                            .dst_set(set)
                            .dst_binding(TEXTURE_BINDING)
                            .dst_array_element(index)
                            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE);
                        write.descriptor_count = 1;
                        write.p_image_info = info;
                        write
                    }),
            );
            // The same into every copy that hides a target, but into the target's slot.
            for h in &self.hiding[slot] {
                for n in 0..batch.len() {
                    let mut write = self.writes[n];
                    if write.dst_array_element != h.target {
                        write.dst_set = h.set;
                        self.writes.push(write);
                    }
                }
            }
            // SAFETY: the slot's previous frame has finished (FrameLoop::begin waited) and
            // nothing of the new one has bound this set or a copy of it, so no command
            // buffer uses them; writes apply in order; each points at one info in
            // write_infos, which is not touched until after the call; every view is alive
            // (destroyed textures outlive their pending writes, see destroy()).
            unsafe { self.gpu.device.update_descriptor_sets(&self.writes, &[]) };
            self.writes.clear();
            self.write_infos.clear();
        }
        self.pending[slot].clear();
        if self.path == TextureTablePath::Fixed {
            self.hide_targets(slot);
        }
    }

    /// On the fixed table, after `slot`'s copy of the set was written: gives every render
    /// target it shows now a copy that hides it ([`Hiding`]), and takes the copies of
    /// those it shows no more.
    fn hide_targets(&mut self, slot: usize) {
        let shows_target = |textures: &[Option<Texture>], shown: &[bool], i: u32| {
            shown[i as usize] && textures[i as usize].as_ref().is_some_and(|t| t.target)
        };
        let (textures, shown) = (&self.textures, &self.shown[slot]);
        let spare = &mut self.spare_sets;
        self.hiding[slot].retain(|h| {
            let stays = shows_target(textures, shown, h.target);
            if !stays {
                spare.push(h.set);
            }
            stays
        });
        let missing = self.textures[0]
            .as_ref()
            .map(|m| m.image.view)
            .expect("missing texture");
        for i in 1..self.textures.len() as u32 {
            if !shows_target(&self.textures, &self.shown[slot], i)
                || self.hiding[slot].iter().any(|h| h.target == i)
            {
                continue;
            }
            let set = match self.spare_sets.pop() {
                Some(set) => Some(set),
                None if self.hiding_room > 0 => {
                    let layouts = [self.layout];
                    let info = vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(self.pool)
                        .set_layouts(&layouts);
                    // SAFETY: the pool was made with room for `hiding_room` more sets
                    // of this layout; they are freed with it.
                    let made = unsafe { self.gpu.device.allocate_descriptor_sets(&info) };
                    self.hiding_room -= 1;
                    made.ok().and_then(|sets| sets.first().copied())
                }
                None => None,
            };
            let Some(set) = set else {
                if !self.hiding_refused {
                    self.hiding_refused = true;
                    eprintln!(
                        "[gpu] the texture table shows more render targets than it can hide from the passes into them"
                    );
                }
                break;
            };
            let copy = [vk::CopyDescriptorSet::default()
                .src_set(self.sets[slot])
                .src_binding(TEXTURE_BINDING)
                .dst_set(set)
                .dst_binding(TEXTURE_BINDING)
                .descriptor_count(self.slots.capacity)];
            let info = [vk::DescriptorImageInfo::default()
                .image_view(missing)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let hide = [vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(TEXTURE_BINDING)
                .dst_array_element(i)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&info)];
            // SAFETY: as the writes of `flush_writes`: no command buffer uses `set` (a new
            // one, or one whose last frames have finished) and none is recording with the
            // frame's own, which is only read; every slot of that one holds a live view.
            // Two calls: one call would make its writes before its copies.
            unsafe {
                self.gpu.device.update_descriptor_sets(&[], &copy);
                self.gpu.device.update_descriptor_sets(&hide, &[]);
            }
            self.hiding[slot].push(Hiding { target: i, set });
        }
    }

    /// Binds this frame's set at set 0 for graphics and compute.
    ///
    pub(crate) fn set(&self, slot: usize) -> vk::DescriptorSet {
        self.sets[slot]
    }
}

impl Drop for TextureTable {
    fn drop(&mut self) {
        let gpu = &self.gpu;
        let d = &gpu.device;
        // SAFETY: the owner drops the table once the GPU is idle (the frame loop waits in
        // its Drop), so nothing uses these objects.
        unsafe {
            for t in self.textures.drain(..).flatten() {
                t.image.destroy(gpu);
                if let Some(r) = t.replacement {
                    r.image.destroy(gpu);
                }
            }
            for r in self.retiring.drain(..) {
                r.image.destroy(gpu);
            }
            for c in self.cancelled.drain(..) {
                c.image.destroy(gpu);
            }
            for (_, _, image) in self.orphans.drain(..) {
                image.destroy(gpu);
            }
            if self.pool != vk::DescriptorPool::null() {
                d.destroy_descriptor_pool(self.pool, None);
            }
            if self.layout != vk::DescriptorSetLayout::null() {
                d.destroy_descriptor_set_layout(self.layout, None);
            }
            for &s in &self.samplers {
                if s != vk::Sampler::null() {
                    d.destroy_sampler(s, None);
                }
            }
        }
    }
}

/// The missing texture: a 2×2 checkerboard of 8×8-texel squares, magenta top left.
fn missing_pixels() -> Vec<u8> {
    let half = MISSING_SIZE / 2;
    (0..MISSING_SIZE * MISSING_SIZE)
        .flat_map(|i| {
            let (x, y) = (i % MISSING_SIZE, i / MISSING_SIZE);
            MISSING_COLORS[usize::from((x < half) != (y < half))]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Few slots are few whatever made the table so: a small table of update-after-bind
    /// or ordinary sets shares them as the fixed one does.
    #[test]
    fn a_small_table_of_any_kind_has_few_slots() {
        use TextureTablePath::{Fixed, Ordinary, UpdateAfterBind};
        for path in [Fixed, Ordinary, UpdateAfterBind] {
            assert!(few_slots(path, 128) && few_slots(path, 256), "{path:?}");
        }
        assert!(few_slots(Fixed, 1024));
        assert!(!few_slots(Ordinary, 1024) && !few_slots(UpdateAfterBind, 1024));
    }

    #[test]
    fn slots_skip_the_missing_texture_and_are_reused() {
        let mut s = Slots::new(4);
        assert_eq!(s.take(), Some(1));
        assert_eq!(s.take(), Some(2));
        assert_eq!(s.take(), Some(3));
        assert_eq!(s.take(), None);
        s.give_back(2);
        assert_eq!(s.take(), Some(2));
        assert_eq!(s.take(), None);
    }

    #[test]
    fn texture_descriptions_are_checked() {
        let ok = TextureDesc::rgba8(256, 64);
        assert!(ok.check(16384).is_ok());
        assert!(
            TextureDesc {
                mip_levels: 9,
                ..ok
            }
            .check(16384)
            .is_ok()
        );
        assert!(
            TextureDesc {
                mip_levels: 10,
                ..ok
            }
            .check(16384)
            .is_err()
        );
        assert!(
            TextureDesc {
                mip_levels: 0,
                ..ok
            }
            .check(16384)
            .is_err()
        );
        assert!(ok.check(128).is_err());
        assert!(TextureDesc::rgba8(0, 4).check(16384).is_err());
        assert!(
            TextureDesc {
                format: vk::Format::BC1_RGB_UNORM_BLOCK,
                ..ok
            }
            .check(16384)
            .is_err()
        );
    }

    #[test]
    fn missing_texture_is_a_checkerboard() {
        let p = missing_pixels();
        assert_eq!(p.len(), (MISSING_SIZE * MISSING_SIZE * 4) as usize);
        let at = |x: u32, y: u32| {
            let i = ((y * MISSING_SIZE + x) * 4) as usize;
            [p[i], p[i + 1], p[i + 2], p[i + 3]]
        };
        assert_eq!(at(0, 0), MISSING_COLORS[0]);
        assert_eq!(at(15, 15), MISSING_COLORS[0]);
        assert_eq!(at(8, 0), MISSING_COLORS[1]);
        assert_eq!(at(0, 8), MISSING_COLORS[1]);
    }

    #[test]
    fn samplers_stay_inside_the_portability_subset() {
        // No LOD bias (samplerMipLodBias) and no comparison (mutableComparisonSamplers):
        // a sampler that needs one has to check the device's PortabilitySubset first.
        for s in SamplerId::ALL {
            let i = s.info();
            assert_eq!(i.mip_lod_bias, 0.0, "{s:?}");
            assert_eq!(i.compare_enable, vk::FALSE, "{s:?}");
            assert_eq!(i.anisotropy_enable, vk::FALSE, "{s:?}");
        }
    }

    #[test]
    fn sampler_ids_are_dense() {
        for (i, s) in SamplerId::ALL.iter().enumerate() {
            assert_eq!(s.index(), i as u32);
        }
    }
}
