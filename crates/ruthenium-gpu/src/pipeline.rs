//! Pipelines: one shared layout, a closed table built in parallel at start-up, and a
//! `VkPipelineCache` kept on disk so later launches skip shader compilation. The cache
//! file is named after the GPU, the driver's cache id and a hash of everything Ruthenium
//! builds pipelines from ([`interface_hash`]): a build with other shaders or another
//! interface starts a cache of its own, cold, and the same build always finds its own,
//! warm.
//!
//! Nothing here runs per frame. A frame never creates a pipeline (vanilla compiles a missing
//! pipeline in the middle of a frame).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ash::vk;
use ash::vk::TaggedStructure;

use crate::device::{Gpu, TextureTablePath, VertexAttribute};
use crate::memory::{Buffer, Image, MemoryUse};
use crate::textures::TextureTable;
use crate::{Error, VkContext};

/// Bytes in the single push-constant range of the shared layout: the minimum every Vulkan
/// device supports (`maxPushConstantsSize`).
pub const PUSH_CONSTANT_BYTES: u32 = 128;

/// Stages that may read push constants. `vkCmdPushConstants` must use exactly these.
pub const PUSH_CONSTANT_STAGES: vk::ShaderStageFlags = vk::ShaderStageFlags::from_raw(
    vk::ShaderStageFlags::VERTEX.as_raw() | vk::ShaderStageFlags::FRAGMENT.as_raw(),
);

/// `VkPipelineCacheHeaderVersionOne`: 16 bytes of ids, then the cache UUID.
const HEADER_BYTES: usize = 16 + vk::UUID_SIZE;

/// Part of [`interface_hash`]: raise it when what [`build_one`] makes of a
/// [`GraphicsDesc`] changes (its fixed state, its attachments) in a way the hashed values
/// don't show.
const PIPELINE_STATE_VERSION: u32 = 2;

/// Cache files of other builds kept beside the current one, newest first: enough to
/// switch between a few builds (an A/B comparison) without any of them starting cold.
const OTHER_CACHES_KEPT: usize = 3;

/// A hash that is the same on every platform, toolchain and run (64-bit FNV-1a), for
/// naming files after what they were made from.
#[derive(Clone, Copy, Debug)]
pub struct InterfaceHash(u64);

impl Default for InterfaceHash {
    fn default() -> InterfaceHash {
        InterfaceHash(0xcbf2_9ce4_8422_2325)
    }
}

impl InterfaceHash {
    pub fn bytes(&mut self, bytes: &[u8]) -> &mut InterfaceHash {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        self
    }

    pub fn u32(&mut self, v: u32) -> &mut InterfaceHash {
        self.bytes(&v.to_le_bytes())
    }

    /// A string or a blob, with its length, so that two in a row can't run together.
    pub fn blob(&mut self, bytes: &[u8]) -> &mut InterfaceHash {
        self.u32(bytes.len() as u32).bytes(bytes)
    }

    /// SPIR-V words, with their count.
    pub fn words(&mut self, words: &[u32]) -> &mut InterfaceHash {
        self.u32(words.len() as u32);
        for &w in words {
            self.u32(w);
        }
        self
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// A hash of everything the pipelines in `descs` are built from: their compiled SPIR-V
/// and state, and the interface they share with the renderer (the push-constant range,
/// the texture table's bindings, size and samplers, the frame data's binding, vertex
/// layouts, depth and culling). The driver's own cache id covers the rest.
pub fn interface_hash(descs: &[GraphicsDesc], textures: &TextureTable) -> u64 {
    let mut h = InterfaceHash::default();
    h.u32(PIPELINE_STATE_VERSION)
        .u32(PUSH_CONSTANT_BYTES)
        .u32(PUSH_CONSTANT_STAGES.as_raw());
    textures.hash_interface(&mut h);
    crate::frame_data::hash_interface(&mut h);
    crate::occlusion::hash_interface(&mut h);
    h.u32(descs.len() as u32);
    for d in descs {
        h.blob(d.name.as_bytes())
            .u32(d.topology.as_raw() as u32)
            .u32(match d.blend {
                Blend::Opaque => 0,
                Blend::Alpha => 1,
                Blend::Glow => 2,
                Blend::Multiply => 3,
                Blend::Invert => 4,
                Blend::Darken => 5,
                Blend::Premultiplied => 6,
                Blend::DepthOnly => 7,
                Blend::Add => 8,
                Blend::DarkenAlpha => 9,
            })
            .u32(match d.depth {
                Depth::None => 0,
                Depth::Ignore => 1,
                Depth::TestAndWrite => 2,
                Depth::Test => 3,
                Depth::Decal => 4,
                Depth::TestDecal => 5,
                Depth::NoAttachments => 6,
            })
            .u32(u32::from(d.cull_back) | u32::from(d.cull_front) << 1);
        match &d.vertex_input {
            None => h.u32(0),
            Some(v) => {
                h.u32(v.stride)
                    .u32(v.attributes.len() as u32)
                    .u32(u32::from(v.per_instance))
                    .u32(v.instance_stride)
                    .u32(v.instance_attributes.len() as u32);
                for a in v.attributes {
                    h.u32(a.offset).u32(a.format.as_raw() as u32);
                }
                for a in v.instance_attributes {
                    h.u32(a.offset).u32(a.format.as_raw() as u32);
                }
                &mut h
            }
        };
        h.words(d.vertex).words(d.fragment);
        match d.vertex_spec0 {
            None => h.u32(0),
            Some(v) => h.u32(1).u32(v),
        };
    }
    h.finish()
}

/// The start of the name of every cache file of one GPU model.
fn cache_file_prefix(vendor: u32, device: u32) -> String {
    format!("pipelines-{vendor:04x}-{device:04x}-")
}

/// The cache file of one GPU, driver cache id and interface hash.
fn cache_file_name(vendor: u32, device: u32, uuid: &[u8; vk::UUID_SIZE], interface: u64) -> String {
    let uuid: String = uuid.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}{uuid}-{interface:016x}.bin",
        cache_file_prefix(vendor, device)
    )
}

/// Which of `files` (name and modification time) to delete after saving `own`: cache
/// files of the same GPU model for other drivers or other builds, except the
/// [`OTHER_CACHES_KEPT`] used last.
fn stale_caches(
    mut files: Vec<(String, std::time::SystemTime)>,
    own: &str,
    prefix: &str,
) -> Vec<String> {
    files.retain(|(name, _)| name != own && name.starts_with(prefix) && name.ends_with(".bin"));
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    files
        .into_iter()
        .skip(OTHER_CACHES_KEPT)
        .map(|(name, _)| name)
        .collect()
}

/// The driver's pipeline cache, loaded from and saved to one file per GPU, driver and
/// interface hash.
pub struct PipelineCache {
    gpu: Arc<Gpu>,
    raw: vk::PipelineCache,
    path: Option<PathBuf>,
    saved_len: usize,
    interface: u64,
    loaded_len: usize,
}

impl std::fmt::Debug for PipelineCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipelineCache")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl PipelineCache {
    /// Opens the cache of this GPU and `interface` ([`interface_hash`]) in `dir` (`None`:
    /// in memory only, nothing saved). A missing, unreadable or foreign file just starts
    /// an empty cache.
    pub fn open(gpu: Arc<Gpu>, dir: Option<&Path>, interface: u64) -> Result<PipelineCache, Error> {
        let caps = gpu.caps();
        let path = dir.map(|d| {
            d.join(cache_file_name(
                caps.vendor_id,
                caps.device_id,
                &caps.pipeline_cache_uuid,
                interface,
            ))
        });
        let data = match &path {
            Some(p) => match std::fs::read(p) {
                Ok(bytes)
                    if header_matches(
                        &bytes,
                        caps.vendor_id,
                        caps.device_id,
                        &caps.pipeline_cache_uuid,
                    ) =>
                {
                    // Used now: pruning keeps the caches used last, and a warm cache
                    // may never be written again.
                    if let Ok(f) = std::fs::File::options().append(true).open(p) {
                        let _ = f.set_modified(std::time::SystemTime::now());
                    }
                    bytes
                }
                Ok(_) => {
                    eprintln!(
                        "[gpu] ignoring {}: made by another GPU or driver",
                        p.display()
                    );
                    Vec::new()
                }
                Err(_) => Vec::new(),
            },
            None => Vec::new(),
        };
        let info = vk::PipelineCacheCreateInfo::default().initial_data(&data);
        // SAFETY: the data is empty or carries this device's cache header (the driver
        // validates the rest).
        let raw = unsafe { gpu.device.create_pipeline_cache(&info, None) }
            .ctx("vkCreatePipelineCache")?;
        match &path {
            Some(p) => eprintln!(
                "[gpu] pipeline cache {}: {}",
                p.file_name().unwrap_or_default().to_string_lossy(),
                match data.len() {
                    0 => "new (cold)".to_owned(),
                    n => format!("{:.1} KiB loaded (warm)", n as f64 / 1024.0),
                }
            ),
            None => eprintln!("[gpu] pipeline cache: off"),
        }
        Ok(PipelineCache {
            gpu,
            raw,
            path,
            saved_len: data.len(),
            interface,
            loaded_len: data.len(),
        })
    }

    pub fn raw(&self) -> vk::PipelineCache {
        self.raw
    }

    /// The interface hash in the cache's file name.
    pub fn interface(&self) -> u64 {
        self.interface
    }

    /// Bytes loaded from the file when the cache was opened: none on a cold start.
    pub fn loaded_bytes(&self) -> usize {
        self.loaded_len
    }

    /// Whether the cache is kept in a file.
    pub fn on_disk(&self) -> bool {
        self.path.is_some()
    }

    /// Writes the cache to disk if it grew since it was loaded or last saved. The file is
    /// replaced atomically (written beside it, then renamed).
    pub fn save(&mut self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        // SAFETY: live cache; the driver synchronises access internally.
        let data = unsafe { self.gpu.device.get_pipeline_cache_data(self.raw) }
            .map_err(|e| e.to_string())?;
        if data.len() == self.saved_len {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, &data).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.saved_len = data.len();
        self.prune(path);
        Ok(())
    }

    /// Deletes the cache files of this GPU model that other drivers and builds left
    /// behind, but for the few used last. Failures don't matter: they are only a cache.
    fn prune(&self, path: &Path) {
        let (Some(dir), Some(own)) = (path.parent(), path.file_name()) else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let files = entries
            .flatten()
            .filter_map(|e| {
                let modified = e.metadata().ok()?.modified().ok()?;
                Some((e.file_name().to_string_lossy().into_owned(), modified))
            })
            .collect();
        let caps = self.gpu.caps();
        let prefix = cache_file_prefix(caps.vendor_id, caps.device_id);
        for name in stale_caches(files, &own.to_string_lossy(), &prefix) {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
}

impl Drop for PipelineCache {
    fn drop(&mut self) {
        if let Err(e) = self.save() {
            eprintln!("[gpu] could not save the pipeline cache: {e}");
        }
        // SAFETY: pipeline creation that used the cache has returned.
        unsafe { self.gpu.device.destroy_pipeline_cache(self.raw, None) };
    }
}

fn header_matches(data: &[u8], vendor: u32, device: u32, uuid: &[u8; vk::UUID_SIZE]) -> bool {
    if data.len() < HEADER_BYTES {
        return false;
    }
    let word = |i: usize| u32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().expect("4 bytes"));
    word(0) as usize >= HEADER_BYTES
        && word(1) == vk::PipelineCacheHeaderVersion::ONE.as_raw() as u32
        && word(2) == vendor
        && word(3) == device
        && data[16..HEADER_BYTES] == uuid[..]
}

/// How a pipeline's colour output combines with the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    /// Overwrite.
    Opaque,
    /// Straight alpha: `src.a * src + (1 - src.a) * dst`; alpha accumulates likewise.
    Alpha,
    /// Light added to what is there: `src.a * src + dst`; the target's alpha becomes
    /// the source's (vanilla's blend of the sun, the moon and the stars).
    Glow,
    /// The source added to what is there, alpha and all: `src + dst`
    /// (`BlendFunction.ADDITIVE`, vanilla's blend of Nausea's overlay).
    Add,
    /// What is there multiplied by the source, twice: `2 * src * dst`, so that a source
    /// of half grey leaves it as it is, a darker one darkens and a lighter one lightens
    /// it; the target's alpha becomes the source's (vanilla's blend of the cracks in a
    /// block being broken).
    Multiply,
    /// What is there turned to its opposite where the source is white:
    /// `(1 - dst) * src + (1 - src) * dst`; the target's alpha becomes the source's
    /// (vanilla's blend of the crosshair).
    Invert,
    /// What is there darkened by the source: `(1 - src) * dst`; the target's alpha
    /// stays (vanilla's blend of the vignette).
    Darken,
    /// What is there darkened by the source's scalar alpha: `(1 - src.a) * dst`; the
    /// target's alpha stays (fast path for grayscale `R8_UNORM` vignette).
    DarkenAlpha,
    /// Alpha already multiplied in: `src + (1 - src.a) * dst` (a layer drawn over
    /// nothing, laid over a picture).
    Premultiplied,
    /// Nothing written to the colour at all: what is drawn only leaves its depth
    /// (vanilla's water mask, whose colour target writes nothing).
    DepthOnly,
}

/// How much nearer a [`Depth::Decal`] is drawn: steps of the depth format, and times the
/// slope of the surface.
const DECAL_STEPS: f32 = 10.0;
const DECAL_SLOPE: f32 = 1.0;

/// How a pipeline uses the depth attachment of the passes it draws in. A pipeline only
/// draws in passes that match: with a depth attachment or without.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// Its passes have no depth attachment (the menus, off-screen passes).
    None,
    /// Its passes have one, which it neither tests nor writes (the HUD over the world).
    Ignore,
    /// A fragment is kept if it is as near as what is there or nearer, and written.
    /// Depth is reversed ([`crate::DepthTarget`]): greater is nearer.
    TestAndWrite,
    /// Kept by the same test, and not written: what is drawn behind everything that
    /// wrote its depth before it (the sky after the terrain).
    Test,
    /// As [`Depth::TestAndWrite`], and drawn a little nearer than it is, so that it lies over
    /// a surface in its own plane (the text on a sign): by its slope and ten steps more.
    Decal,
    /// As [`Depth::Decal`], but not written (the cracks in a block being broken).
    TestDecal,
    /// Attachment-less pass (`rasterizerDiscardEnable = VK_TRUE`, vertex-only): runs
    /// vertex shaders without binding colour or depth attachments (`CullWrite`).
    NoAttachments,
}

/// The layout of the one vertex buffer a pipeline reads (binding 0, a vertex per
/// `stride` bytes, or with `per_instance` an instance per `stride` bytes, every vertex of
/// an instance reading the same); the attribute at index `i` is the shader's input at
/// location `i`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VertexInput {
    pub stride: u32,
    pub attributes: &'static [VertexAttribute],
    pub per_instance: bool,
    /// Optional second vertex buffer binding (binding 1, `VK_VERTEX_INPUT_RATE_INSTANCE`)
    /// carrying per-instance attributes at locations `attributes.len()..`.
    pub instance_stride: u32,
    pub instance_attributes: &'static [VertexAttribute],
}

/// One graphics pipeline of the closed set: what differs between pipelines. Everything
/// else is shared: the layout, dynamic viewport and scissor, one colour attachment in
/// the target's format.
#[derive(Clone, Copy, Debug)]
pub struct GraphicsDesc {
    pub name: &'static str,
    pub vertex: &'static [u32],
    pub fragment: &'static [u32],
    pub topology: vk::PrimitiveTopology,
    pub blend: Blend,
    /// `None`: the shaders pull everything from push constants and the frame's data.
    pub vertex_input: Option<VertexInput>,
    pub depth: Depth,
    /// Leave out triangles seen from behind: those whose corners go round clockwise on
    /// the target. (A face whose corners go round counter-clockwise seen from its front
    /// in the world does so on the target too, when the projection draws the world the
    /// right way up.)
    pub cull_back: bool,
    /// Leave out triangles seen from the front instead: for a second pass that draws the
    /// backs of what a first pass drew the fronts of.
    pub cull_front: bool,
    /// Optional `u32` SPIR-V specialization constant for `constant_id = 0` in the vertex stage.
    pub vertex_spec0: Option<u32>,
}

impl GraphicsDesc {
    /// A pipeline of the menus: no vertex buffer, no depth, nothing culled.
    pub const fn flat(
        name: &'static str,
        vertex: &'static [u32],
        fragment: &'static [u32],
        blend: Blend,
    ) -> GraphicsDesc {
        GraphicsDesc {
            name,
            vertex,
            fragment,
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            blend,
            vertex_input: None,
            depth: Depth::None,
            cull_back: false,
            cull_front: false,
            vertex_spec0: None,
        }
    }
}

/// The one pipeline layout every pipeline uses: the descriptor sets (set 0 is the texture
/// table) and the push-constant range. Created once and never rebuilt, so descriptor sets
/// bound in a frame stay valid when the pipelines are rebuilt.
pub struct PipelineLayout {
    gpu: Arc<Gpu>,
    raw: vk::PipelineLayout,
}

impl std::fmt::Debug for PipelineLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipelineLayout").finish_non_exhaustive()
    }
}

impl PipelineLayout {
    pub fn new(
        gpu: Arc<Gpu>,
        set_layouts: &[vk::DescriptorSetLayout],
    ) -> Result<PipelineLayout, Error> {
        let ranges = [vk::PushConstantRange::default()
            .stage_flags(PUSH_CONSTANT_STAGES)
            .size(PUSH_CONSTANT_BYTES)];
        let info = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(set_layouts)
            .push_constant_ranges(&ranges);
        // SAFETY: plain object creation; destroyed in Drop.
        let raw = unsafe { gpu.device.create_pipeline_layout(&info, None) }
            .ctx("vkCreatePipelineLayout")?;
        Ok(PipelineLayout { gpu, raw })
    }

    pub fn raw(&self) -> vk::PipelineLayout {
        self.raw
    }
}

impl Drop for PipelineLayout {
    fn drop(&mut self) {
        // SAFETY: the owner drops the layout after the pipelines built with it and once no
        // frame that bound it is pending (the frame loop waits in its Drop).
        unsafe { self.gpu.device.destroy_pipeline_layout(self.raw, None) };
    }
}

/// What the warm-up draws need, kept until the pipelines go.
struct WarmUp {
    colour: Image,
    depth: Option<Image>,
    vertices: Option<Buffer>,
}

/// Every pipeline, built for one colour format and one depth format with the shared
/// layout. Pipelines may be built in stages ([`Self::build_subset`], then
/// [`Self::ensure_all`]): unbuilt slots hold a null handle until their stage runs.
pub struct Pipelines {
    gpu: Arc<Gpu>,
    pipelines: Vec<vk::Pipeline>,
    /// What each was built from, by index.
    descs: Vec<GraphicsDesc>,
    format: vk::Format,
    depth_format: vk::Format,
    warm_up: Option<WarmUp>,
    /// Whether each pipeline has had its warm-up draw recorded.
    warmed: Vec<bool>,
    /// Whether each pipeline draws one instance per draw ([`Self::one_instance_per_draw`]).
    one_instance: Vec<bool>,
}

impl std::fmt::Debug for Pipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pipelines")
            .field("count", &self.pipelines.len())
            .field("format", &self.format)
            .finish()
    }
}

/// Builds the pipelines at `indices` in parallel with bounded concurrency (at most the
/// host CPU parallelism, capped at 16) so 90+ pipelines do not oversubscribe the OS
/// scheduler or driver compilation locks.
fn build_indices(
    gpu: &Gpu,
    cache_raw: vk::PipelineCache,
    layout: vk::PipelineLayout,
    descs: &[GraphicsDesc],
    indices: &[usize],
    format: vk::Format,
    depth_format: vk::Format,
) -> Vec<(usize, Result<vk::Pipeline, Error>)> {
    if indices.is_empty() {
        return Vec::new();
    }
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 16)
        .min(indices.len());
    if workers == 1 {
        return indices
            .iter()
            .map(|&i| {
                (
                    i,
                    build_one(gpu, cache_raw, layout, &descs[i], format, depth_format),
                )
            })
            .collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                let next = &next;
                s.spawn(move || {
                    let mut out = Vec::new();
                    loop {
                        let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if k >= indices.len() {
                            break;
                        }
                        let i = indices[k];
                        out.push((
                            i,
                            build_one(gpu, cache_raw, layout, &descs[i], format, depth_format),
                        ));
                    }
                    out
                })
            })
            .collect();
        let mut results = Vec::with_capacity(indices.len());
        for h in handles {
            results.extend(h.join().expect("pipeline build thread panicked"));
        }
        results
    })
}

impl Pipelines {
    /// Builds every pipeline in `descs` (index = id) for colour targets of `format` and
    /// the device's depth format, with `layout`, in parallel, through `cache`; then
    /// saves the cache if it grew.
    pub fn build(
        gpu: Arc<Gpu>,
        cache: &mut PipelineCache,
        layout: &PipelineLayout,
        descs: &[GraphicsDesc],
        format: vk::Format,
    ) -> Result<Pipelines, Error> {
        let all: Vec<usize> = (0..descs.len()).collect();
        Self::build_subset(gpu, cache, layout, descs, &all, format)
    }

    /// Builds only the pipelines listed in `initial` right away, leaving the rest null
    /// until [`Self::ensure_all`] is called. All `descs` are retained so indices and the
    /// pipeline cache interface stay stable across stages.
    pub fn build_subset(
        gpu: Arc<Gpu>,
        cache: &mut PipelineCache,
        layout: &PipelineLayout,
        descs: &[GraphicsDesc],
        initial: &[usize],
        format: vk::Format,
    ) -> Result<Pipelines, Error> {
        let started = Instant::now();
        let layout_raw = layout.raw;
        let depth_format = gpu.depth_format();
        // On the fixed table nothing marks an index as non-uniform any more, so what
        // was marked must not differ within a draw: those pipelines draw their instances
        // one by one.
        let fixed = gpu.caps().texture_table == TextureTablePath::Fixed;
        let one_instance = descs
            .iter()
            .map(|d| {
                fixed
                    && (crate::fixed_table::indexes_non_uniformly(d.vertex)
                        || crate::fixed_table::indexes_non_uniformly(d.fragment))
            })
            .collect();
        let mut set = Pipelines {
            gpu,
            pipelines: vec![vk::Pipeline::null(); descs.len()],
            descs: descs.to_vec(),
            format,
            depth_format,
            warm_up: None,
            warmed: vec![false; descs.len()],
            one_instance,
        };
        let results = build_indices(
            &set.gpu,
            cache.raw(),
            layout_raw,
            &set.descs,
            initial,
            format,
            depth_format,
        );
        // Keep what was built so Drop frees it even if another one failed.
        let mut first_error = None;
        for (i, r) in results {
            match r {
                Ok(p) => set.pipelines[i] = p,
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        if let Some(e) = first_error {
            return Err(e);
        }
        if let Err(e) = cache.save() {
            eprintln!("[gpu] could not save the pipeline cache: {e}");
        }
        eprintln!(
            "[gpu] {} pipeline(s) for {format:?} in {:.1} ms",
            initial.len(),
            started.elapsed().as_secs_f64() * 1e3
        );
        Ok(set)
    }

    /// Whether every pipeline in this set has been built.
    pub fn all_built(&self) -> bool {
        self.pipelines.iter().all(|&p| p != vk::Pipeline::null())
    }

    /// Builds any pipelines not yet created (e.g. world pipelines deferred past
    /// start-up), saves the pipeline cache if it grew, and returns how many pipelines
    /// were built.
    pub fn ensure_all(
        &mut self,
        cache: &mut PipelineCache,
        layout: &PipelineLayout,
    ) -> Result<usize, Error> {
        let missing: Vec<usize> = self
            .pipelines
            .iter()
            .enumerate()
            .filter_map(|(i, &p)| (p == vk::Pipeline::null()).then_some(i))
            .collect();
        if missing.is_empty() {
            return Ok(0);
        }
        let started = Instant::now();
        let results = build_indices(
            &self.gpu,
            cache.raw(),
            layout.raw,
            &self.descs,
            &missing,
            self.format,
            self.depth_format,
        );
        let mut first_error = None;
        for (i, r) in results {
            match r {
                Ok(p) => self.pipelines[i] = p,
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        if let Some(e) = first_error {
            return Err(e);
        }
        if let Err(e) = cache.save() {
            eprintln!("[gpu] could not save the pipeline cache: {e}");
        }
        eprintln!(
            "[gpu] {} remaining pipeline(s) for {:?} in {:.1} ms",
            missing.len(),
            self.format,
            started.elapsed().as_secs_f64() * 1e3
        );
        Ok(missing.len())
    }

    pub fn get(&self, index: usize) -> vk::Pipeline {
        let raw = self.pipelines[index];
        debug_assert!(
            raw != vk::Pipeline::null(),
            "pipeline {index} ({}) was used before it was built",
            self.descs[index].name
        );
        raw
    }

    pub fn format(&self) -> vk::Format {
        self.format
    }

    /// The format of the depth attachment the pipelines that have one were built for.
    pub fn depth_format(&self) -> vk::Format {
        self.depth_format
    }

    /// Whether the pipeline at `index` draws in passes with a depth attachment.
    pub fn has_depth(&self, index: usize) -> bool {
        !matches!(self.descs[index].depth, Depth::None | Depth::NoAttachments)
    }

    /// Whether the pipeline at `index` draws in an attachment-less rasterizer-discard pass.
    pub fn is_no_attachments(&self, index: usize) -> bool {
        self.descs[index].depth == Depth::NoAttachments
    }

    /// Whether the pipeline at `index` reads a vertex buffer.
    pub fn has_vertex_input(&self, index: usize) -> bool {
        self.descs[index].vertex_input.is_some()
    }

    /// Whether the pipeline at `index` draws one instance per draw: on the fixed texture
    /// table ([`TextureTablePath::Fixed`]), a pipeline whose shaders take a texture's
    /// index from the instance. Every draw then reads one texture, which is all that
    /// table's device can do. A [`crate::Pass`] splits the draws it is given, and takes
    /// no draw commands from a buffer for such a pipeline.
    pub fn one_instance_per_draw(&self, index: usize) -> bool {
        self.one_instance[index]
    }

    /// Whether [`Self::record_warm_up`] has run for every built pipeline.
    pub fn warmed_up(&self) -> bool {
        self.pipelines
            .iter()
            .zip(&self.warmed)
            .all(|(&p, &w)| p == vk::Pipeline::null() || w)
    }

    /// Destroys the temporary 1×1 colour/depth/vertex scratch resources used for pipeline
    /// warm-up once the frame that ran `warm_up` has finished on the GPU.
    ///
    /// # Safety
    /// No submitted or pending GPU work may still reference the warm-up resources.
    pub unsafe fn release_warm_up(&mut self) {
        if let Some(w) = self.warm_up.take() {
            // SAFETY: guaranteed by the caller.
            unsafe {
                w.colour.destroy(&self.gpu);
                if let Some(depth) = w.depth {
                    depth.destroy(&self.gpu);
                }
                if let Some(vertices) = w.vertices {
                    vertices.destroy(&self.gpu);
                }
            }
        }
    }

    /// Records one draw with every built pipeline not yet warmed into a 1×1 scratch
    /// target, with zeroed push constants (texture 0: the missing texture). Some drivers
    /// finish compiling, or upload shader code, only at a pipeline's first draw; this
    /// moves that to the first frame each stage is built instead of the frame that first
    /// needs the pipeline. Recorded through [`crate::Encoder::warm_up`] before the
    /// frame's passes; later calls do nothing until more pipelines are built.
    ///
    /// # Safety
    /// `cmd` is recording a frame on the graphics queue, outside a render pass, with every
    /// descriptor set of `layout` (the layout these pipelines were built with) bound: the
    /// texture table, with its missing texture ready, and the frame's data.
    pub(crate) unsafe fn record_warm_up(
        &mut self,
        cmd: vk::CommandBuffer,
        layout: vk::PipelineLayout,
    ) -> Result<(), Error> {
        if self.warmed_up() {
            return Ok(());
        }
        let started = Instant::now();
        let one = vk::Extent2D {
            width: 1,
            height: 1,
        };
        let needs_depth = self.pipelines.iter().enumerate().any(|(i, &p)| {
            p != vk::Pipeline::null()
                && !self.warmed[i]
                && !matches!(self.descs[i].depth, Depth::None | Depth::NoAttachments)
        });
        let needs_no_depth = self.pipelines.iter().enumerate().any(|(i, &p)| {
            p != vk::Pipeline::null() && !self.warmed[i] && self.descs[i].depth == Depth::None
        });
        let needs_no_attachments = self.pipelines.iter().enumerate().any(|(i, &p)| {
            p != vk::Pipeline::null()
                && !self.warmed[i]
                && self.descs[i].depth == Depth::NoAttachments
        });
        let needs_vertices = self.pipelines.iter().enumerate().any(|(i, &p)| {
            p != vk::Pipeline::null() && !self.warmed[i] && self.descs[i].vertex_input.is_some()
        });
        if self.warm_up.is_none() {
            let colour = Image::new_2d(
                &self.gpu,
                self.format,
                one,
                1,
                vk::ImageUsageFlags::COLOR_ATTACHMENT,
            )?;
            // Kept from here on, so that Drop frees what was made if a later step fails.
            self.warm_up = Some(WarmUp {
                colour,
                depth: None,
                vertices: None,
            });
        }
        let warm_up = self.warm_up.as_mut().expect("created above");
        if needs_depth && warm_up.depth.is_none() {
            warm_up.depth = Some(Image::new_2d(
                &self.gpu,
                self.depth_format,
                one,
                1,
                vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
            )?);
        }
        // Three vertices of the widest layout. Their bytes are whatever the memory
        // holds: the shaders draw nothing with zeroed push constants.
        if needs_vertices && warm_up.vertices.is_none() {
            let widest = self
                .descs
                .iter()
                .filter_map(|d| d.vertex_input.map(|v| v.stride.max(v.instance_stride)))
                .max();
            if let Some(stride) = widest {
                warm_up.vertices = Some(Buffer::new(
                    &self.gpu,
                    u64::from(stride) * 3,
                    vk::BufferUsageFlags::VERTEX_BUFFER,
                    MemoryUse::GpuOnly,
                )?);
            }
        }
        let gpu = &*self.gpu;
        let d = &gpu.device;
        let area = vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: one,
        };
        let viewport = vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            min_depth: 0.0,
            max_depth: 1.0,
        };
        let push = [0u8; PUSH_CONSTANT_BYTES as usize];
        let mut count = 0usize;
        // One pass for the pipelines without a depth attachment, one for those with.
        for with_depth in [false, true] {
            if (!with_depth && !needs_no_depth) || (with_depth && !needs_depth) {
                continue;
            }
            let depth = warm_up.depth.as_ref().filter(|_| with_depth);
            if with_depth && depth.is_none() {
                continue;
            }
            let mut barriers = vec![
                vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                    .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                    .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .image(warm_up.colour.raw)
                    .subresource_range(crate::swapchain::COLOR_RANGE),
            ];
            if let Some(depth) = depth {
                barriers.push(
                    vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::NONE)
                        .src_access_mask(vk::AccessFlags2::NONE)
                        .dst_stage_mask(crate::encoder::DEPTH_STAGES)
                        .dst_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
                        .old_layout(vk::ImageLayout::UNDEFINED)
                        .new_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                        .image(depth.raw)
                        .subresource_range(crate::depth::DEPTH_RANGE),
                );
            }
            let attachments = [vk::RenderingAttachmentInfo::default()
                .image_view(warm_up.colour.view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::DONT_CARE)
                .store_op(vk::AttachmentStoreOp::DONT_CARE)];
            let depth_attachment = depth.map(|depth| {
                vk::RenderingAttachmentInfo::default()
                    .image_view(depth.view)
                    .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                    .load_op(vk::AttachmentLoadOp::CLEAR)
                    .store_op(vk::AttachmentStoreOp::DONT_CARE)
            });
            let mut rendering = vk::RenderingInfo::default()
                .render_area(area)
                .layer_count(1)
                .color_attachments(&attachments);
            if let Some(a) = &depth_attachment {
                rendering = rendering.depth_attachment(a);
            }
            // SAFETY: guaranteed by the caller; the targets and the vertex buffer are
            // alive until these pipelines are dropped, which happens only once no
            // submitted frame uses them.
            unsafe {
                gpu.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().image_memory_barriers(&barriers),
                );
                gpu.cmd_begin_rendering(cmd, &rendering);
                d.cmd_set_viewport(cmd, 0, &[viewport]);
                d.cmd_set_scissor(cmd, 0, &[area]);
                d.cmd_push_constants(cmd, layout, PUSH_CONSTANT_STAGES, 0, &push);
                if let Some(vertices) = &warm_up.vertices {
                    d.cmd_bind_vertex_buffers(cmd, 0, &[vertices.raw, vertices.raw], &[0, 0]);
                }
                for (i, (&p, desc)) in self.pipelines.iter().zip(&self.descs).enumerate() {
                    if p != vk::Pipeline::null()
                        && !self.warmed[i]
                        && desc.depth != Depth::NoAttachments
                        && (desc.depth != Depth::None) == with_depth
                    {
                        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p);
                        d.cmd_draw(cmd, 3, 1, 0, 0);
                        self.warmed[i] = true;
                        count += 1;
                    }
                }
                gpu.cmd_end_rendering(cmd);
            }
        }
        if needs_no_attachments {
            let rendering = vk::RenderingInfo::default()
                .render_area(area)
                .layer_count(1);
            // SAFETY: guaranteed by the caller; zero-attachment rasterizer-discard pass.
            unsafe {
                gpu.cmd_begin_rendering(cmd, &rendering);
                d.cmd_set_viewport(cmd, 0, &[viewport]);
                d.cmd_set_scissor(cmd, 0, &[area]);
                d.cmd_push_constants(cmd, layout, PUSH_CONSTANT_STAGES, 0, &push);
                for (i, (&p, desc)) in self.pipelines.iter().zip(&self.descs).enumerate() {
                    if p != vk::Pipeline::null()
                        && !self.warmed[i]
                        && desc.depth == Depth::NoAttachments
                    {
                        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p);
                        d.cmd_draw(cmd, 1, 1, 0, 0);
                        self.warmed[i] = true;
                        count += 1;
                    }
                }
                gpu.cmd_end_rendering(cmd);
            }
        }
        eprintln!(
            "[gpu] warm-up draws for {count} pipeline(s) recorded in {:.2} ms",
            started.elapsed().as_secs_f64() * 1e3
        );
        Ok(())
    }
}

impl Drop for Pipelines {
    fn drop(&mut self) {
        let d = &self.gpu.device;
        // SAFETY: the owner drops Pipelines only once no submitted frame uses them (the
        // frame loop waits for the GPU before it is dropped or before a rebuild).
        unsafe {
            for &p in &self.pipelines {
                if p != vk::Pipeline::null() {
                    d.destroy_pipeline(p, None);
                }
            }
            if let Some(w) = self.warm_up.take() {
                w.colour.destroy(&self.gpu);
                if let Some(depth) = w.depth {
                    depth.destroy(&self.gpu);
                }
                if let Some(vertices) = w.vertices {
                    vertices.destroy(&self.gpu);
                }
            }
        }
    }
}

fn shader_module(gpu: &Gpu, name: &str, code: &[u32]) -> Result<vk::ShaderModule, Error> {
    // For the fixed table, the module as its device takes it.
    let fixed;
    let code = if gpu.caps().texture_table == TextureTablePath::Fixed {
        fixed = crate::fixed_table::fixed_table_spirv(code, gpu.caps().texture_slots).map_err(
            |why| Error::Unsupported(format!("{name}: no shader for the fixed table: {why}")),
        )?;
        &fixed[..]
    } else {
        code
    };
    let info = vk::ShaderModuleCreateInfo::default().code(code);
    // SAFETY: the code is SPIR-V compiled for Vulkan 1.2 by `cargo xtask shaders`.
    unsafe { gpu.device.create_shader_module(&info, None) }.map_err(|result| {
        eprintln!("[gpu] shader module for {name} failed");
        Error::Vk {
            call: "vkCreateShaderModule",
            result,
        }
    })
}

fn build_one(
    gpu: &Gpu,
    cache: vk::PipelineCache,
    layout: vk::PipelineLayout,
    d: &GraphicsDesc,
    format: vk::Format,
    depth_format: vk::Format,
) -> Result<vk::Pipeline, Error> {
    let no_attachments = d.depth == Depth::NoAttachments;
    let vs = shader_module(gpu, d.name, d.vertex)?;
    let fs = if no_attachments {
        None
    } else {
        match shader_module(gpu, d.name, d.fragment) {
            Ok(m) => Some(m),
            Err(e) => {
                // SAFETY: just created, unused.
                unsafe { gpu.device.destroy_shader_module(vs, None) };
                return Err(e);
            }
        }
    };
    let spec_bytes = d.vertex_spec0.map(u32::to_ne_bytes);
    let spec_map = [vk::SpecializationMapEntry::default()
        .constant_id(0)
        .offset(0)
        .size(4)];
    let spec_info = spec_bytes.as_ref().map(|bytes| {
        vk::SpecializationInfo::default()
            .map_entries(&spec_map)
            .data(bytes)
    });
    let mut vert_stage = vk::PipelineShaderStageCreateInfo::default()
        .stage(vk::ShaderStageFlags::VERTEX)
        .module(vs)
        .name(c"main");
    if let Some(info) = spec_info.as_ref() {
        vert_stage = vert_stage.specialization_info(info);
    }
    let mut stages = Vec::with_capacity(2);
    stages.push(vert_stage);
    if let Some(fs) = fs {
        stages.push(
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fs)
                .name(c"main"),
        );
    }
    let mut bindings = Vec::new();
    let mut attributes = Vec::new();
    if let Some(v) = d.vertex_input {
        bindings.push(
            vk::VertexInputBindingDescription::default()
                .binding(0)
                .stride(v.stride)
                .input_rate(if v.per_instance {
                    vk::VertexInputRate::INSTANCE
                } else {
                    vk::VertexInputRate::VERTEX
                }),
        );
        for (location, a) in v.attributes.iter().enumerate() {
            attributes.push(
                vk::VertexInputAttributeDescription::default()
                    .location(location as u32)
                    .binding(0)
                    .format(a.format)
                    .offset(a.offset),
            );
        }
        if !v.instance_attributes.is_empty() {
            bindings.push(
                vk::VertexInputBindingDescription::default()
                    .binding(1)
                    .stride(v.instance_stride)
                    .input_rate(vk::VertexInputRate::INSTANCE),
            );
            let base_loc = v.attributes.len() as u32;
            for (i, a) in v.instance_attributes.iter().enumerate() {
                attributes.push(
                    vk::VertexInputAttributeDescription::default()
                        .location(base_loc + i as u32)
                        .binding(1)
                        .format(a.format)
                        .offset(a.offset),
                );
            }
        }
    }
    let vertex_input = if !bindings.is_empty() {
        vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes)
    } else {
        vk::PipelineVertexInputStateCreateInfo::default()
    };
    let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(d.topology);
    let viewport = vk::PipelineViewportStateCreateInfo::default()
        .viewport_count(1)
        .scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default()
        .rasterizer_discard_enable(no_attachments)
        .polygon_mode(vk::PolygonMode::FILL)
        .cull_mode(match (d.cull_back, d.cull_front) {
            (false, false) => vk::CullModeFlags::NONE,
            (true, false) => vk::CullModeFlags::BACK,
            (false, true) => vk::CullModeFlags::FRONT,
            (true, true) => vk::CullModeFlags::FRONT_AND_BACK,
        })
        .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
        // Depth is reversed: what is added brings a fragment nearer.
        .depth_bias_enable(matches!(d.depth, Depth::Decal | Depth::TestDecal))
        .depth_bias_constant_factor(DECAL_STEPS)
        .depth_bias_slope_factor(DECAL_SLOPE)
        .line_width(1.0);
    let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
        .depth_test_enable(matches!(
            d.depth,
            Depth::TestAndWrite | Depth::Test | Depth::Decal | Depth::TestDecal
        ))
        .depth_write_enable(matches!(d.depth, Depth::TestAndWrite | Depth::Decal))
        .depth_compare_op(vk::CompareOp::GREATER_OR_EQUAL);
    let multisample = vk::PipelineMultisampleStateCreateInfo::default()
        .rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let attachment = match d.blend {
        Blend::Opaque => vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA),
        Blend::Alpha => vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA),
        Blend::Glow => vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(vk::BlendFactor::ONE)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ZERO)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA),
        Blend::Add => vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::ONE)
            .dst_color_blend_factor(vk::BlendFactor::ONE)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA),
        Blend::Multiply => vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::DST_COLOR)
            .dst_color_blend_factor(vk::BlendFactor::SRC_COLOR)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ZERO)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA),
        Blend::Invert => vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::ONE_MINUS_DST_COLOR)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_COLOR)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ZERO)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA),
        Blend::Darken => vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::ZERO)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_COLOR)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ZERO)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA),
        Blend::DarkenAlpha => vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::ZERO)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ZERO)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA),
        Blend::Premultiplied => vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::ONE)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA),
        Blend::DepthOnly => vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::empty()),
    };
    let attachments = [attachment];
    let blend = if no_attachments {
        vk::PipelineColorBlendStateCreateInfo::default()
    } else {
        vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments)
    };
    let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
    let formats = [format];
    let mut rendering = if no_attachments {
        vk::PipelineRenderingCreateInfo::default().depth_attachment_format(vk::Format::UNDEFINED)
    } else {
        vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(&formats)
            .depth_attachment_format(match d.depth {
                Depth::None | Depth::NoAttachments => vk::Format::UNDEFINED,
                Depth::Ignore
                | Depth::TestAndWrite
                | Depth::Test
                | Depth::Decal
                | Depth::TestDecal => depth_format,
            })
    };
    let info = vk::GraphicsPipelineCreateInfo::default()
        .stages(&stages)
        .vertex_input_state(&vertex_input)
        .input_assembly_state(&input_assembly)
        .viewport_state(&viewport)
        .rasterization_state(&raster)
        .multisample_state(&multisample)
        .depth_stencil_state(&depth_stencil)
        .color_blend_state(&blend)
        .dynamic_state(&dynamic)
        .layout(layout)
        .push(&mut rendering);
    // SAFETY: every pointer in info outlives the call; the cache is internally synchronised,
    // so threads may build through it at once.
    let result = unsafe {
        gpu.device
            .create_graphics_pipelines(cache, std::slice::from_ref(&info), None)
    };
    // SAFETY: modules may be destroyed once the pipeline is created.
    unsafe {
        gpu.device.destroy_shader_module(vs, None);
        if let Some(fs) = fs {
            gpu.device.destroy_shader_module(fs, None);
        }
    }
    match result {
        Ok(p) => Ok(p[0]),
        Err((_, result)) => {
            eprintln!("[gpu] pipeline {} failed", d.name);
            Err(Error::Vk {
                call: "vkCreateGraphicsPipelines",
                result,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(vendor: u32, device: u32, uuid: [u8; 16]) -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(&(HEADER_BYTES as u32).to_le_bytes());
        h.extend_from_slice(&1u32.to_le_bytes());
        h.extend_from_slice(&vendor.to_le_bytes());
        h.extend_from_slice(&device.to_le_bytes());
        h.extend_from_slice(&uuid);
        h.extend_from_slice(&[0xAB; 64]);
        h
    }

    #[test]
    fn the_interface_hash_is_fnv_1a() {
        // Published test vectors of 64-bit FNV-1a.
        assert_eq!(InterfaceHash::default().finish(), 0xcbf2_9ce4_8422_2325);
        assert_eq!(
            InterfaceHash::default().bytes(b"a").finish(),
            0xaf63_dc4c_8601_ec8c
        );
        assert_eq!(
            InterfaceHash::default().bytes(b"foobar").finish(),
            0x8594_4171_f739_67e8
        );
        // Lengths are part of it: the same bytes split differently hash differently.
        let split = |a: &[u8], b: &[u8]| InterfaceHash::default().blob(a).blob(b).finish();
        assert_ne!(split(b"ab", b"c"), split(b"a", b"bc"));
        let words = |w: &[u32]| InterfaceHash::default().words(w).finish();
        assert_ne!(words(&[1, 2]), words(&[1, 3]));
        assert_ne!(words(&[1]), words(&[1, 0]));
    }

    #[test]
    fn cache_files_are_named_after_gpu_driver_and_interface() {
        let uuid = [0xABu8; 16];
        let name = cache_file_name(0x10de, 0x28e0, &uuid, 0x0123_4567_89ab_cdef);
        assert_eq!(
            name,
            "pipelines-10de-28e0-abababababababababababababababab-0123456789abcdef.bin"
        );
        assert!(name.starts_with(&cache_file_prefix(0x10de, 0x28e0)));
        assert_ne!(name, cache_file_name(0x10de, 0x28e0, &uuid, 1));
    }

    #[test]
    fn old_caches_of_the_same_gpu_are_pruned() {
        let at = |s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s);
        let prefix = cache_file_prefix(0x10de, 0x28e0);
        let files = vec![
            (format!("{prefix}aa-5.bin"), at(5)),
            (format!("{prefix}aa-1.bin"), at(1)),
            (format!("{prefix}aa-own.bin"), at(9)),
            (format!("{prefix}aa-3.bin"), at(3)),
            // Before the hash was part of the name.
            (format!("{prefix}aa.bin"), at(2)),
            (format!("{prefix}aa-4.bin"), at(4)),
            // Another GPU's, and other files: never touched.
            ("pipelines-8086-468b-bb-1.bin".to_owned(), at(0)),
            (format!("{prefix}aa-0.tmp"), at(0)),
            ("servers.dat".to_owned(), at(0)),
        ];
        let mut stale = stale_caches(files, &format!("{prefix}aa-own.bin"), &prefix);
        stale.sort();
        assert_eq!(
            stale,
            vec![format!("{prefix}aa-1.bin"), format!("{prefix}aa.bin")]
        );
    }

    #[test]
    fn cache_header_must_match_the_device() {
        let uuid = [7u8; 16];
        let h = header(0x10de, 0x28e0, uuid);
        assert!(header_matches(&h, 0x10de, 0x28e0, &uuid));
        assert!(!header_matches(&h, 0x8086, 0x28e0, &uuid));
        assert!(!header_matches(&h, 0x10de, 0x468b, &uuid));
        assert!(!header_matches(&h, 0x10de, 0x28e0, &[8u8; 16]));
        assert!(!header_matches(&h[..20], 0x10de, 0x28e0, &uuid));
        assert!(!header_matches(&[], 0x10de, 0x28e0, &uuid));
    }
}
