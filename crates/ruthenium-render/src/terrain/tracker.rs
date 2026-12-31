//! Which sections have a mesh, which need one, and in what order they get it.
//!
//! The level tells what changed through the scene's dirty queue; the tracker turns
//! that into work and keeps, for every section of a loaded chunk, the mesh that is
//! drawn and the [`Stamp`] it was made from. It holds no GPU objects itself: a mesh is
//! whatever the caller stores (`M`), handed back when it is replaced or its chunk goes.
//!
//! Rules it keeps:
//! - A section's chunk left: its mesh goes at once (no geometry outlives its chunk).
//! - A chunk next to a section's own left: its mesh stays as it is, as in vanilla. It is
//!   made again when that chunk is back, which is another load of it.
//! - A new level (another epoch) empties everything.
//! - The dirty queue overflowed, or a level began: every section is compared with the
//!   level again, by its stamp.
//! - A section gets its first mesh only once the eight chunks around its own are
//!   loaded, as in vanilla (`SectionUpdateTracker.hasAllNeighbors`): a chunk at the edge
//!   of what is loaded is not drawn with faces towards chunks that are still to come.
//!   Later changes are meshed whatever is loaded around.
//! - One job per section at a time. A change that arrives while a section is being
//!   meshed keeps it dirty, and it is meshed again afterwards.
//! - The player's own changes go first, then what is nearest the camera.
//!
//! With cave culling ([`Tracker::culled`]) it also keeps what the visibility graph
//! says is reached from the camera, and only those sections are meshed and drawn:
//! - It tells the graph what it learns ([`Event`]s): the chunks that come and go, and
//!   every section's connectivity, as its mesh gives it. A new mesh's connectivity is
//!   added to the old one's as soon as its result is taken (what it opens is reached a
//!   few frames sooner) and replaces it when the mesh is drawn.
//! - A section of nothing but air needs no job: it has nothing to draw and connects
//!   everything.
//! - A dirty section the graph does not reach waits, dirty, until it does. The player's
//!   own changes are meshed wherever they are.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;
use std::time::Instant;

use ruthenium_sim::scene::{Around, Neighbourhood, Scene, SectionKey, Stamp, WHOLE_COLUMN, dirty};
use ruthenium_sim::world::{BlockPlane, Column};

use super::camera::View;
use super::table::BlockTable;
use super::visibility::{Connectivity, Delta, Event};

/// Fast non-cryptographic hasher for integer section keys (replaces SipHash on hot
/// per-section lookups during `sync`, `reach`, and `next_job`).
#[derive(Default)]
struct SectionHasher(u64);

impl Hasher for SectionHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(5) ^ u64::from(b);
            self.0 = self.0.wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }

    #[inline]
    fn write_i32(&mut self, i: i32) {
        self.0 = self.0.rotate_left(5) ^ (i as u32 as u64);
        self.0 = self.0.wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

type SectionMap<V> = HashMap<SectionKey, V, BuildHasherDefault<SectionHasher>>;

/// A section the tracker knows. Kept small: every pass over the sections reads these.
#[derive(Debug, Default)]
struct Entry {
    /// Where the mesh drawn is among the meshes (`None`: nothing to draw, or no mesh
    /// yet) and what it was made from (`None`: never meshed).
    mesh: Option<u32>,
    stamp: Option<Box<Stamp>>,
    /// Why it has to be meshed (again); 0: it doesn't.
    dirty: u8,
    /// A job for it is under way.
    meshing: bool,
    /// It waits in the urgent queue.
    urgent: bool,
    /// It is currently present in the distance-ordered min-heap.
    in_queue: bool,
    /// It is in `dirty_keys`, where it is once however often it changes.
    listed: bool,
    /// Its job is for the player's own change.
    own_job: bool,
    /// Since when it has been dirty, and since when the change its job is for was
    /// known.
    since: Option<Since>,
    in_flight: Option<Since>,
    /// The visibility graph reaches it from the camera (always, without culling).
    reached: bool,
    /// It was nothing but air when last looked at: no mesh, and no job for one.
    empty: bool,
    /// What the graph was last told its faces connect.
    connectivity: Option<Connectivity>,
    /// The batch of events that tells the graph of this load of its chunk: what the
    /// graph said before it had that batch is of another chunk.
    born: u64,
    /// When it first had a mesh, or was first found to be air: what its fade into view
    /// counts from, whatever is meshed there later. Forgotten with its chunk.
    first_at: Option<Instant>,
}

/// A mesh to draw.
#[derive(Debug)]
struct Slot<M> {
    key: SectionKey,
    /// Its section is reached.
    shown: bool,
    /// Its section's `first_at`.
    since: Instant,
    mesh: M,
}

/// A moment on the render thread: the time and the number of the frame being recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Since {
    pub at: Instant,
    pub frame: u64,
}

/// Counters since the tracker was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrackerStats {
    /// Jobs handed out.
    pub jobs: u64,
    /// Of them, for the player's own changes.
    pub urgent_jobs: u64,
    /// Results thrown away because the level had changed under them.
    pub stale: u64,
    /// Comparisons of everything with the level.
    pub rescans: u64,
    /// Times a section waited because chunks around it were not loaded.
    pub waits_for_neighbours: u64,
    /// Levels entered.
    pub epochs: u64,
    /// Jobs by why their section was dirty, a job counted once for each reason: a
    /// first mesh, blocks, light, biomes, block entities, something next to it.
    pub causes: [u64; 6],
}

/// The names of [`TrackerStats::causes`], in order.
pub const CAUSES: [&str; 6] = [
    "first",
    "blocks",
    "light",
    "biomes",
    "block_entities",
    "neighbour",
];

/// A section to mesh.
#[derive(Debug)]
pub(crate) struct Job {
    pub neighbourhood: Neighbourhood,
    /// The player's own change: its upload is urgent too.
    pub urgent: bool,
    /// The section has never had a mesh.
    pub first: bool,
    /// When the tracker learned of the change the job is for ([`Tracker::set_clock`]).
    pub since: Since,
}

/// Structure-of-Arrays culling records parallel to `Tracker::meshes` for 8-wide SIMD
/// frustum culling without touching cold `Slot<M>` metadata on rejected sections.
#[derive(Debug, Default)]
struct CullSoa {
    kx: Vec<i32>,
    ky: Vec<i32>,
    kz: Vec<i32>,
    sx: Vec<f32>,
    sy: Vec<f32>,
    sz: Vec<f32>,
    ex: Vec<f32>,
    ey: Vec<f32>,
    ez: Vec<f32>,
}

impl CullSoa {
    #[inline]
    fn push(&mut self, key: SectionKey, bounds: [[f32; 3]; 2]) {
        self.kx.push(key[0]);
        self.ky.push(key[1]);
        self.kz.push(key[2]);
        self.sx.push(bounds[0][0] + bounds[1][0]);
        self.sy.push(bounds[0][1] + bounds[1][1]);
        self.sz.push(bounds[0][2] + bounds[1][2]);
        self.ex.push(bounds[1][0] - bounds[0][0]);
        self.ey.push(bounds[1][1] - bounds[0][1]);
        self.ez.push(bounds[1][2] - bounds[0][2]);
    }

    #[inline]
    fn set_bounds(&mut self, idx: usize, bounds: [[f32; 3]; 2]) {
        self.sx[idx] = bounds[0][0] + bounds[1][0];
        self.sy[idx] = bounds[0][1] + bounds[1][1];
        self.sz[idx] = bounds[0][2] + bounds[1][2];
        self.ex[idx] = bounds[1][0] - bounds[0][0];
        self.ey[idx] = bounds[1][1] - bounds[0][1];
        self.ez[idx] = bounds[1][2] - bounds[0][2];
    }

    #[inline]
    fn swap(&mut self, a: usize, b: usize) {
        self.kx.swap(a, b);
        self.ky.swap(a, b);
        self.kz.swap(a, b);
        self.sx.swap(a, b);
        self.sy.swap(a, b);
        self.sz.swap(a, b);
        self.ex.swap(a, b);
        self.ey.swap(a, b);
        self.ez.swap(a, b);
    }

    #[inline]
    fn swap_remove(&mut self, at: usize) {
        self.kx.swap_remove(at);
        self.ky.swap_remove(at);
        self.kz.swap_remove(at);
        self.sx.swap_remove(at);
        self.sy.swap_remove(at);
        self.sz.swap_remove(at);
        self.ex.swap_remove(at);
        self.ey.swap_remove(at);
        self.ez.swap_remove(at);
    }

    fn clear(&mut self) {
        self.kx.clear();
        self.ky.clear();
        self.kz.clear();
        self.sx.clear();
        self.sy.clear();
        self.sz.clear();
        self.ex.clear();
        self.ey.clear();
        self.ez.clear();
    }
}

/// See the module docs.
#[derive(Debug)]
pub(crate) struct Tracker<M> {
    epoch: u64,
    sections: SectionMap<Entry>,
    /// Every mesh with its section: `[0..shown_count]` are reached (`shown == true`) and
    /// `[shown_count..]` are cave-hidden (`shown == false`), kept in lockstep with `cull`.
    meshes: Vec<Slot<M>>,
    /// Compact SoA culling records parallel to `meshes` for 8-wide SIMD frustum culling.
    cull: CullSoa,
    shown_count: usize,
    /// Sections whose `dirty` is set and that are reached: the ones waiting for a job.
    dirty_count: usize,
    /// Candidate keys that may be dirty (compact list so `rebuild_heap` avoids scanning
    /// all ~15,000 loaded sections on every 16-block camera crossing).
    dirty_keys: Vec<SectionKey>,
    /// Sections that are reached.
    reached: usize,
    /// With cave culling: the block states, to know air by.
    table: Option<Arc<BlockTable>>,
    /// What the graph has yet to be told, the level it was last told of (its epoch and
    /// its sections' range), and the number of the batch the events being gathered go
    /// in.
    events: Vec<Event>,
    announced: Option<(u64, (i32, i32))>,
    batch: u64,
    urgent: VecDeque<SectionKey>,
    /// Reached dirty sections ordered nearest-first (with key tie-break) to `sorted_for`.
    heap: BinaryHeap<Reverse<(i64, SectionKey)>>,
    /// The sections of a chunk, by y: from the level's lowest section, so many.
    range: (i32, i32),
    /// The sections, by chunk, that had been meshed when their chunk left, of the chunks
    /// not far from the camera ([`Self::was_meshed`]).
    left: HashMap<(i32, i32), Vec<i32>>,
    /// Scratch of [`Self::sync`] and [`Self::evict_hidden`].
    around: Around,
    /// The camera's section `heap` is ordered for (`None` until first `next_job`).
    sorted_for: Option<SectionKey>,
    keys: Vec<(SectionKey, u8)>,
    sync_columns: Vec<Option<Arc<Column>>>,
    evict_scratch: Vec<(i64, SectionKey)>,
    /// The next sync compares everything with the level ([`Tracker::rescan_next`]).
    rescan_next: bool,
    stats: TrackerStats,
    /// The moment changes taken in now are known from.
    now: Since,
    /// Monotonically incremented whenever the set or contents of shown meshes change.
    revision: u64,
    /// Monotonically incremented only when tracked sections are removed or cleared
    /// (so `block_entities.retain` skips re-scans on translucent resorts or remeshes).
    tracked_revision: u64,
}

fn distance(a: SectionKey, b: SectionKey) -> i64 {
    (0..3)
        .map(|i| i64::from(a[i] - b[i]) * i64::from(a[i] - b[i]))
        .sum()
}

impl<M> Tracker<M> {
    /// A tracker of sections that are all meshed and drawn, reached or not.
    pub fn new() -> Tracker<M> {
        Tracker::with(None)
    }

    /// A tracker of sections that are meshed and drawn only where the visibility graph
    /// reaches them: see the module docs.
    pub fn culled(table: Arc<BlockTable>) -> Tracker<M> {
        Tracker::with(Some(table))
    }

    fn with(table: Option<Arc<BlockTable>>) -> Tracker<M> {
        Tracker {
            epoch: 0,
            sections: SectionMap::default(),
            meshes: Vec::new(),
            cull: CullSoa::default(),
            shown_count: 0,
            dirty_count: 0,
            dirty_keys: Vec::new(),
            reached: 0,
            table,
            events: Vec::new(),
            announced: None,
            batch: 0,
            urgent: VecDeque::new(),
            heap: BinaryHeap::new(),
            range: (0, 0),
            left: HashMap::new(),
            around: Around::default(),
            sorted_for: None,
            keys: Vec::new(),
            sync_columns: Vec::new(),
            evict_scratch: Vec::new(),
            rescan_next: false,
            stats: TrackerStats::default(),
            now: Since {
                at: Instant::now(),
                frame: 0,
            },
            revision: 0,
            tracked_revision: 0,
        }
    }

    /// Says what moment it is: the changes [`Self::sync`] takes in from here on are
    /// known since then, which is what a job's [`Job::since`] says. With cave culling a
    /// change in a section that nothing reaches counts from the moment the section is
    /// reached ([`Self::reach`]).
    pub fn set_clock(&mut self, now: Since) {
        self.now = now;
    }

    pub fn stats(&self) -> TrackerStats {
        self.stats
    }

    /// Sections of loaded chunks, sections with a mesh, and sections waiting for a
    /// mesh (with cave culling: the reached ones among the dirty).
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.sections.len(), self.meshes.len(), self.dirty_count)
    }

    /// Sections the visibility graph reaches (all of them, without culling).
    pub fn reached(&self) -> usize {
        self.reached
    }

    /// Every mesh to draw: those of reached sections.
    pub fn meshes(&self) -> impl Iterator<Item = (SectionKey, &M)> + '_ {
        self.meshes[..self.shown_count]
            .iter()
            .map(|s| (s.key, &s.mesh))
    }

    /// Every mesh to draw, with the moment its section first had one (or was first
    /// found to be air): what a section's fade into view counts from.
    #[cfg(test)]
    pub fn meshes_since(&self) -> impl Iterator<Item = (SectionKey, &M, Instant)> + '_ {
        self.meshes[..self.shown_count]
            .iter()
            .map(|s| (s.key, &s.mesh, s.since))
    }

    /// Tests every reached mesh in `[0..shown_count]` against `view`'s frustum in bulk
    /// 8-wide SIMD passes (up to 4096 sections per call) and invokes `on_hit` only for
    /// visible meshes, returning the count tested.
    pub fn for_each_shown_in_frustum(
        &self,
        view: &View,
        mut on_hit: impl FnMut(SectionKey, &M, Instant),
    ) -> u32 {
        const MASK_BLOCK: usize = 512; // 512 bytes = 4096 sections per SIMD call.
        let shown = self.shown_count;
        let meshes = &self.meshes[..shown];
        let kx = &self.cull.kx[..shown];
        let ky = &self.cull.ky[..shown];
        let kz = &self.cull.kz[..shown];
        let sx = &self.cull.sx[..shown];
        let sy = &self.cull.sy[..shown];
        let sz = &self.cull.sz[..shown];
        let ex = &self.cull.ex[..shown];
        let ey = &self.cull.ey[..shown];
        let ez = &self.cull.ez[..shown];
        let total_chunks = shown / 8;
        let mut masks = [0u8; MASK_BLOCK];
        let mut chunk_start = 0usize;
        while chunk_start < total_chunks {
            let block_chunks = (total_chunks - chunk_start).min(MASK_BLOCK);
            let elem_start = chunk_start * 8;
            let elem_end = elem_start + block_chunks * 8;
            view.cull_masks_8(
                &kx[elem_start..elem_end],
                &ky[elem_start..elem_end],
                &kz[elem_start..elem_end],
                &sx[elem_start..elem_end],
                &sy[elem_start..elem_end],
                &sz[elem_start..elem_end],
                &ex[elem_start..elem_end],
                &ey[elem_start..elem_end],
                &ez[elem_start..elem_end],
                &mut masks[..block_chunks],
            );
            // Scan 8 mask bytes (64 sections) at a time so empty words skip 64 culled
            // sections in one cycle.
            let full_words = block_chunks / 8;
            for w in 0..full_words {
                let word = u64::from_le_bytes(masks[w * 8..w * 8 + 8].try_into().unwrap());
                let mut bits = word;
                let word_base = elem_start + w * 64;
                while bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let s = &meshes[word_base + bit];
                    on_hit(s.key, &s.mesh, s.since);
                }
            }
            for (c, &m) in masks[full_words * 8..block_chunks].iter().enumerate() {
                let mut mask = m;
                let base = elem_start + (full_words * 8 + c) * 8;
                while mask != 0 {
                    let lane = mask.trailing_zeros() as usize;
                    mask &= mask - 1;
                    let s = &meshes[base + lane];
                    on_hit(s.key, &s.mesh, s.since);
                }
            }
            chunk_start += block_chunks;
        }
        for i in (total_chunks * 8)..shown {
            let ox = ((kx[i] << 4) - view.block[0]) as f32;
            let oy = ((ky[i] << 4) - view.block[1]) as f32;
            let oz = ((kz[i] << 4) - view.block[2]) as f32;
            let sum = [2.0 * ox + sx[i], 2.0 * oy + sy[i], 2.0 * oz + sz[i]];
            let ext = [ex[i], ey[i], ez[i]];
            if view.sees_sum_ext(sum, ext) {
                let s = &meshes[i];
                on_hit(s.key, &s.mesh, s.since);
            }
        }
        shown as u32
    }

    /// Since when a section has had a result to draw, if it is one to draw; `None` also
    /// for a section that is not tracked.
    pub fn shown_since(&self, key: SectionKey) -> Option<Instant> {
        self.sections
            .get(&key)
            .filter(|e| e.reached)
            .and_then(|e| e.first_at)
    }

    /// Since when the section has had a mesh, whether or not it is reached now.
    pub fn meshed_since(&self, key: SectionKey) -> Option<Instant> {
        self.sections.get(&key).and_then(|e| e.first_at)
    }

    /// Whether the section has had a mesh in this level, its chunk having left since. The
    /// game keeps a section's mesh as long as the section is within the render distance,
    /// whether its chunk is there or not (`ViewArea`, `RenderSection.reset`).
    pub fn was_meshed(&self, key: SectionKey) -> bool {
        self.left
            .get(&(key[0], key[2]))
            .is_some_and(|ys| ys.contains(&key[1]))
    }

    /// Forgets the chunks that left and are more than `within` chunks from the camera's
    /// section, each frame: the game has no sections there (`ViewArea.repositionCamera`),
    /// so one that is back within starts without a mesh.
    pub fn forget_left(&mut self, camera: SectionKey, within: i32) {
        let near = |a: i32, b: i32| i64::from(a.abs_diff(b)) <= i64::from(within);
        self.left
            .retain(|&(x, z), _| near(x, camera[0]) && near(z, camera[2]));
    }

    /// The level the sections are of ([`ruthenium_sim::scene::Terrain::epoch`]), as of
    /// the last [`Self::sync`].
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Whether the section's mesh is made from the level as it is now.
    pub fn is_current(&self, scene: &Scene, key: SectionKey) -> bool {
        self.sections.get(&key).is_some_and(|e| {
            e.dirty == 0
                && !e.meshing
                && e.stamp
                    .as_ref()
                    .is_some_and(|s| scene.is_current_where_loaded(s))
        })
    }

    /// Whether the section is of a loaded chunk.
    pub fn tracks(&self, key: SectionKey) -> bool {
        self.sections.contains_key(&key)
    }

    /// Whether any player-edit (`URGENT`) sections are waiting for a job.
    #[inline]
    pub fn has_urgent(&self) -> bool {
        !self.urgent.is_empty()
    }

    /// Monotonic revision bumped whenever shown meshes are added, removed, replaced,
    /// reach-toggled, or mutated via [`Self::mesh_mut`].
    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Monotonic revision bumped only when tracked sections are removed or cleared.
    #[inline]
    pub fn tracked_revision(&self) -> u64 {
        self.tracked_revision
    }

    /// The mesh drawn for a section, if it has one.
    pub fn mesh(&self, key: SectionKey) -> Option<&M> {
        let index = self.sections.get(&key)?.mesh?;
        Some(&self.meshes[index as usize].mesh)
    }

    /// The mesh drawn for a section, if it has one (bumps [`Self::revision`]).
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn mesh_mut(&mut self, key: SectionKey) -> Option<&mut M> {
        let index = self.sections.get(&key)?.mesh?;
        self.revision = self.revision.wrapping_add(1);
        Some(&mut self.meshes[index as usize].mesh)
    }

    /// Mutable mesh access without bumping [`Self::revision`], for in-place state updates
    /// (`sorting` flag, translucent-only index swaps, or off-screen relocations) where the
    /// caller manages `VisibleCache` coherency directly.
    pub fn mesh_mut_quiet(&mut self, key: SectionKey) -> Option<&mut M> {
        let index = self.sections.get(&key)?.mesh?;
        Some(&mut self.meshes[index as usize].mesh)
    }

    /// Every mesh there is, drawn or not.
    pub fn all_meshes(&self) -> impl Iterator<Item = &M> + '_ {
        self.meshes.iter().map(|s| &s.mesh)
    }

    /// Finds a mesh key matching `pred`, preferring cave-hidden meshes (`[shown_count..]`)
    /// ahead of shown meshes (`[..shown_count]`) so tail-page evacuation avoids disrupting
    /// visible sections whenever possible.
    pub fn find_mesh_key_prefer_hidden(&self, pred: impl Fn(&M) -> bool) -> Option<SectionKey> {
        self.meshes[self.shown_count..]
            .iter()
            .chain(&self.meshes[..self.shown_count])
            .find(|s| pred(&s.mesh))
            .map(|s| s.key)
    }

    /// Evicts unreachable (hidden) meshes furthest from `camera` until at least
    /// `target_bytes` have been reclaimed, moving evicted meshes into `removed`. Evicted
    /// sections stay tracked as unreached and dirty so they re-mesh automatically if the
    /// camera later reaches them again.
    pub fn evict_hidden(
        &mut self,
        camera: SectionKey,
        target_bytes: u64,
        size_of: impl Fn(&M) -> u64,
        removed: &mut Vec<M>,
    ) -> u64 {
        let hidden = self.meshes.len().saturating_sub(self.shown_count);
        if hidden == 0 || target_bytes == 0 {
            return 0;
        }
        let mut candidates = std::mem::take(&mut self.evict_scratch);
        candidates.clear();
        candidates.extend(
            self.meshes[self.shown_count..]
                .iter()
                .map(|s| (distance(s.key, camera), s.key)),
        );
        // Evict furthest unreachable sections first.
        candidates.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        let mut freed = 0u64;
        for &(_, key) in &candidates {
            if freed >= target_bytes {
                break;
            }
            let Some(e) = self.sections.get_mut(&key) else {
                continue;
            };
            if e.reached || e.meshing {
                continue;
            }
            let Some(index) = e.mesh.take() else {
                continue;
            };
            e.stamp = None;
            if e.dirty == 0 {
                e.dirty = dirty::LOADED;
            }
            let mesh = self.take_mesh(index);
            freed += size_of(&mesh);
            removed.push(mesh);
        }
        self.evict_scratch = candidates;
        freed
    }

    /// Says which batch the events gathered from here on are sent in.
    pub fn set_batch(&mut self, batch: u64) {
        self.batch = batch;
    }

    /// Whether the graph has yet to be told something.
    pub fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// What the graph has to be told since the last call, in order.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Takes in what the graph says changed in what it reaches.
    pub fn reach(&mut self, delta: &Delta) {
        for (keys, reached) in [(&delta.added, true), (&delta.removed, false)] {
            for key in keys {
                let Some(e) = self.sections.get_mut(key) else {
                    continue;
                };
                // Said of a chunk that was at this place before.
                if delta.seq < e.born || e.reached == reached {
                    continue;
                }
                e.reached = reached;
                let mesh_index = e.mesh;
                if reached {
                    self.reached += 1;
                } else {
                    self.reached -= 1;
                }
                if e.dirty != 0 {
                    if reached {
                        // Only now does its change wait to be shown.
                        e.since = Some(self.now);
                        self.dirty_count += 1;
                        if !std::mem::replace(&mut e.listed, true) {
                            self.dirty_keys.push(*key);
                        }
                        if !e.meshing
                            && !e.in_queue
                            && let Some(camera) = self.sorted_for
                        {
                            e.in_queue = true;
                            self.heap.push(Reverse((distance(*key, camera), *key)));
                        }
                    } else {
                        self.dirty_count -= 1;
                    }
                }
                if let Some(index) = mesh_index {
                    self.set_mesh_shown(index as usize, reached);
                }
            }
        }
    }

    /// What a mesh says its section's faces connect. `shown`: the mesh is the one
    /// drawn now. Until then what it connects is added to what the mesh before it did.
    pub fn connect(&mut self, key: SectionKey, connectivity: Connectivity, shown: bool) {
        if self.table.is_none() {
            return;
        }
        let Some(e) = self.sections.get_mut(&key) else {
            return;
        };
        let next = match e.connectivity {
            Some(old) if !shown => old.union(connectivity),
            _ => connectivity,
        };
        if e.connectivity != Some(next) {
            e.connectivity = Some(next);
            self.events.push(Event::Section {
                key,
                connectivity: next,
            });
        }
    }

    /// Swaps two mesh slots (keeping `meshes`, `cull`, and `sections[..].mesh` in sync).
    fn swap_slots(&mut self, a: usize, b: usize) {
        if a == b {
            return;
        }
        self.meshes.swap(a, b);
        self.cull.swap(a, b);
        let ka = self.meshes[a].key;
        let kb = self.meshes[b].key;
        if let Some(ea) = self.sections.get_mut(&ka) {
            ea.mesh = Some(a as u32);
        }
        if let Some(eb) = self.sections.get_mut(&kb) {
            eb.mesh = Some(b as u32);
        }
    }

    /// Moves a mesh slot across the `shown_count` partition boundary when its reach changes.
    fn set_mesh_shown(&mut self, index: usize, shown: bool) {
        if self.meshes[index].shown == shown {
            return;
        }
        self.revision = self.revision.wrapping_add(1);
        self.meshes[index].shown = shown;
        if shown {
            let dst = self.shown_count;
            self.shown_count += 1;
            self.swap_slots(index, dst);
        } else {
            self.shown_count -= 1;
            let dst = self.shown_count;
            self.swap_slots(index, dst);
        }
    }

    /// Takes the mesh at `index` out; the mesh that takes its place is told where it
    /// is now, preserving the `[0..shown_count]` partition.
    fn take_mesh(&mut self, index: u32) -> M {
        self.revision = self.revision.wrapping_add(1);
        let mut at = index as usize;
        if at < self.shown_count {
            self.shown_count -= 1;
            let dst = self.shown_count;
            self.swap_slots(at, dst);
            at = dst;
        }
        let slot = self.meshes.swap_remove(at);
        self.cull.swap_remove(at);
        // The section whose mesh this was has none now. Its entry may still be there (it
        // draws nothing for now, or its mesh went for memory), and moving the mesh to the
        // end of those shown has just written the mesh's place into it again: left there,
        // that place would be taken for the section's own when it next has a mesh, and
        // another section's mesh replaced or a place past the end of the list asked for.
        if let Some(e) = self.sections.get_mut(&slot.key) {
            e.mesh = None;
        }
        if let Some(moved) = self.meshes.get(at)
            && let Some(e) = self.sections.get_mut(&moved.key)
        {
            e.mesh = Some(at as u32);
        }
        slot.mesh
    }

    /// A section's entry, made if it has none: reached at once without culling.
    fn entry(&mut self, key: SectionKey) -> &mut Entry {
        let (always, born) = (self.table.is_none(), self.batch);
        let reached = &mut self.reached;
        self.sections.entry(key).or_insert_with(|| {
            *reached += usize::from(always);
            Entry {
                reached: always,
                born,
                ..Entry::default()
            }
        })
    }

    fn mark(&mut self, key: SectionKey, flags: u8) {
        let (always, born) = (self.table.is_none(), self.batch);
        let reached = &mut self.reached;
        let e = self.sections.entry(key).or_insert_with(|| {
            *reached += usize::from(always);
            Entry {
                reached: always,
                born,
                ..Entry::default()
            }
        });
        Self::mark_entry(
            key,
            e,
            flags,
            self.now,
            self.sorted_for,
            &mut self.dirty_count,
            &mut self.dirty_keys,
            &mut self.heap,
            &mut self.urgent,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn mark_entry(
        key: SectionKey,
        e: &mut Entry,
        flags: u8,
        now: Since,
        sorted_for: Option<SectionKey>,
        dirty_count: &mut usize,
        dirty_keys: &mut Vec<SectionKey>,
        heap: &mut BinaryHeap<Reverse<(i64, SectionKey)>>,
        urgent: &mut VecDeque<SectionKey>,
    ) {
        if e.dirty == 0 && e.reached {
            *dirty_count += 1;
            if !std::mem::replace(&mut e.listed, true) {
                dirty_keys.push(key);
            }
            if !e.meshing
                && !e.in_queue
                && let Some(camera) = sorted_for
            {
                e.in_queue = true;
                heap.push(Reverse((distance(key, camera), key)));
            }
        }
        if e.since.is_none() {
            e.since = Some(now);
        }
        e.dirty |= flags.max(1);
        if flags & dirty::URGENT != 0 && !e.urgent {
            e.urgent = true;
            urgent.push_back(key);
        }
    }

    /// Has the next [`Self::sync`] compare every loaded section with the level, as
    /// when a level begins: after a resource reload, every section is meshed again.
    pub fn rescan_next(&mut self) {
        self.rescan_next = true;
    }

    /// Forgets everything; the meshes go to `removed`.
    pub fn clear(&mut self, removed: &mut Vec<M>) {
        self.sections.clear();
        self.left.clear();
        removed.extend(self.meshes.drain(..).map(|s| s.mesh));
        self.cull.clear();
        self.shown_count = 0;
        self.revision = self.revision.wrapping_add(1);
        self.tracked_revision = self.tracked_revision.wrapping_add(1);
        self.dirty_count = 0;
        self.dirty_keys.clear();
        self.reached = 0;
        // The graph is told of the level anew before anything else of it.
        self.announced = None;
        self.urgent.clear();
        self.heap.clear();
        self.sorted_for = None;
    }

    /// Forgets a chunk's sections: by their keys, not by going through every section
    /// there is, as chunks leave by the row.
    fn remove_column(&mut self, x: i32, z: i32, removed: &mut Vec<M>) {
        let (lowest, count) = self.range;
        let mut any_removed = false;
        let mut meshed = Vec::new();
        for y in lowest..lowest + count {
            let Some(e) = self.sections.remove(&[x, y, z]) else {
                continue;
            };
            any_removed = true;
            if e.first_at.is_some() {
                meshed.push(y);
            }
            self.dirty_count -= usize::from(e.dirty != 0 && e.reached);
            self.reached -= usize::from(e.reached);
            if let Some(index) = e.mesh {
                removed.push(self.take_mesh(index));
            }
        }
        if !meshed.is_empty() {
            self.left.insert((x, z), meshed);
        }
        if any_removed {
            self.tracked_revision = self.tracked_revision.wrapping_add(1);
        }
        if self.table.is_some() {
            self.events.push(Event::Unloaded { x, z });
        }
    }

    /// Whether a section of a chunk (by its place from the level's lowest) is nothing
    /// but air, as far as that can be told without looking at every block.
    fn is_air(&self, column: Option<&Arc<Column>>, index: usize) -> bool {
        Self::is_air_with(self.table.as_deref(), column, index)
    }

    fn is_air_with(table: Option<&BlockTable>, column: Option<&Arc<Column>>, index: usize) -> bool {
        let (Some(table), Some(column)) = (table, column) else {
            return false;
        };
        column
            .sections()
            .get(index)
            .is_some_and(|p| matches!(p.blocks, BlockPlane::Uniform(s) if table.is_air(s)))
    }

    /// A section turned out to be nothing but air: it has nothing to draw, needs no
    /// job and connects everything.
    fn set_empty(&mut self, key: SectionKey, removed: &mut Vec<M>) {
        let now = self.now.at;
        let e = self.entry(key);
        e.empty = true;
        e.first_at.get_or_insert(now);
        e.stamp = None;
        e.since = None;
        e.connectivity = Some(Connectivity::ALL);
        let waiting = std::mem::take(&mut e.dirty) != 0 && e.reached;
        let mesh = e.mesh.take();
        self.dirty_count -= usize::from(waiting);
        if let Some(index) = mesh {
            removed.push(self.take_mesh(index));
        }
    }

    /// Goes through a loaded chunk's sections. `anew`: it is another load of the chunk,
    /// and all of them are marked dirty. Otherwise those that have a mesh are marked if
    /// the level no longer is what their mesh was made from (a chunk around them that
    /// has left since is no reason to mesh them again), and those without a mesh as
    /// wanting their first; the level around the chunk is read once for all of them.
    /// With cave culling, sections of air are set aside and the graph is told of the
    /// chunk.
    #[allow(clippy::too_many_arguments)]
    fn refresh_column(
        &mut self,
        scene: &Scene,
        x: i32,
        z: i32,
        column: Option<&Arc<Column>>,
        flags: u8,
        anew: bool,
        removed: &mut Vec<M>,
    ) {
        let mut around = std::mem::take(&mut self.around);
        if !anew {
            scene.around(x, z, &mut around);
        }
        let culled = self.table.is_some();
        let (always, born) = (!culled, self.batch);
        let (lowest, count) = self.range;
        let mut known = Vec::with_capacity(if culled { count as usize } else { 0 });
        for (index, y) in (lowest..lowest + count).enumerate() {
            let key = [x, y, z];
            if self.is_air(column, index) {
                self.set_empty(key, removed);
                known.push(Some(Connectivity::ALL));
                continue;
            }
            if anew {
                let reached = &mut self.reached;
                let e = self.sections.entry(key).or_insert_with(|| {
                    *reached += usize::from(always);
                    Entry {
                        reached: always,
                        born,
                        ..Entry::default()
                    }
                });
                e.empty = false;
                Self::mark_entry(
                    key,
                    e,
                    flags,
                    self.now,
                    self.sorted_for,
                    &mut self.dirty_count,
                    &mut self.dirty_keys,
                    &mut self.heap,
                    &mut self.urgent,
                );
                if culled {
                    known.push(e.connectivity);
                }
            } else {
                let conn = if let Some(e) = self.sections.get_mut(&key) {
                    let stale = match e.stamp.as_ref() {
                        Some(stamp) => !around.is_current_where_loaded(stamp),
                        None => true,
                    };
                    e.empty = false;
                    if stale {
                        Self::mark_entry(
                            key,
                            e,
                            flags,
                            self.now,
                            self.sorted_for,
                            &mut self.dirty_count,
                            &mut self.dirty_keys,
                            &mut self.heap,
                            &mut self.urgent,
                        );
                    }
                    e.connectivity
                } else {
                    self.mark(key, flags);
                    None
                };
                if culled {
                    known.push(conn);
                }
            }
        }
        if culled {
            self.events.push(Event::Chunk {
                x,
                z,
                sections: known,
            });
        }
        self.around = around;
    }

    /// Takes in what changed in the level since the last call. Meshes that must not
    /// be drawn any more (their chunk left, or the level is another) go to `removed`.
    /// Returns `true` when the scene moved to a new level epoch.
    pub fn sync(&mut self, scene: &Scene, removed: &mut Vec<M>) -> bool {
        let mut keys = std::mem::take(&mut self.keys);
        keys.clear();
        let drained = scene.drain_dirty(&mut keys);
        let epoch_changed = drained.epoch != self.epoch;
        if epoch_changed {
            self.clear(removed);
            self.epoch = drained.epoch;
            self.stats.epochs += 1;
        }
        let rescan = drained.rescan.is_some() || std::mem::take(&mut self.rescan_next);
        if rescan {
            self.stats.rescans += 1;
            let (dims, columns) = scene.with_terrain(|t| {
                (
                    t.dims(),
                    t.columns()
                        .map(|(k, c)| (k, Arc::clone(c)))
                        .collect::<Vec<((i32, i32), Arc<Column>)>>(),
                )
            });
            self.range = (dims.min_section, dims.sections);
            let level = Some((self.epoch, self.range));
            if self.table.is_some() && self.announced != level {
                self.announced = level;
                self.events.push(Event::Level {
                    lowest: self.range.0,
                    count: self.range.1,
                });
            }
            // What is tracked of chunks that are gone.
            let loaded: std::collections::HashSet<(i32, i32)> =
                columns.iter().map(|&(k, _)| k).collect();
            let mut gone: Vec<(i32, i32)> = self
                .sections
                .keys()
                .map(|k| (k[0], k[2]))
                .filter(|c| !loaded.contains(c))
                .collect();
            gone.sort_unstable();
            gone.dedup();
            for (x, z) in gone {
                self.remove_column(x, z, removed);
            }
            for ((x, z), col) in columns {
                self.refresh_column(scene, x, z, Some(&col), dirty::LOADED, false, removed);
            }
        } else if epoch_changed || !keys.is_empty() {
            // Snapshot `dims` and every column referenced by `keys` under a single read
            // lock so streaming waves do not bounce `scene`'s terrain `RwLock` per chunk.
            let mut sync_columns = std::mem::take(&mut self.sync_columns);
            sync_columns.clear();
            let dims = scene.with_terrain(|t| {
                let dims = t.dims();
                if !keys.is_empty() {
                    sync_columns.reserve(keys.len());
                    for &(key, _) in &keys {
                        sync_columns.push(t.column(key[0], key[2]).cloned());
                    }
                }
                dims
            });
            self.range = (dims.min_section, dims.sections);
            let level = Some((self.epoch, self.range));
            if self.table.is_some() && self.announced != level {
                self.announced = level;
                self.events.push(Event::Level {
                    lowest: self.range.0,
                    count: self.range.1,
                });
            }
            if !keys.is_empty() {
                let (lowest, count) = self.range;
                for (&(key, flags), col) in keys.iter().zip(sync_columns.iter()) {
                    let (x, z) = (key[0], key[2]);
                    if key[1] == WHOLE_COLUMN {
                        let Some(col) = col.as_ref() else {
                            self.remove_column(x, z, removed);
                            continue;
                        };
                        // Another load of the chunk: whatever was made of the one before
                        // is of a chunk that is gone.
                        let anew = flags & (dirty::LOADED | dirty::UNLOADED) != 0;
                        self.refresh_column(
                            scene,
                            x,
                            z,
                            Some(col),
                            flags & !dirty::UNLOADED,
                            anew,
                            removed,
                        );
                    } else if (lowest..lowest + count).contains(&key[1])
                        && (self.sections.contains_key(&key) || col.is_some())
                    {
                        if let Some(e) = self.sections.get_mut(&key) {
                            if e.empty {
                                if Self::is_air_with(
                                    self.table.as_deref(),
                                    col.as_ref(),
                                    (key[1] - lowest) as usize,
                                ) {
                                    continue;
                                }
                                e.empty = false;
                            }
                            Self::mark_entry(
                                key,
                                e,
                                flags,
                                self.now,
                                self.sorted_for,
                                &mut self.dirty_count,
                                &mut self.dirty_keys,
                                &mut self.heap,
                                &mut self.urgent,
                            );
                        } else {
                            self.mark(key, flags);
                        }
                    }
                }
            }
            sync_columns.clear();
            self.sync_columns = sync_columns;
        }
        if rescan && !keys.is_empty() {
            // The sections the player changed among them are still to go first. The chunks
            // have just been gone through as they are now.
            keys.retain(|(key, _)| key[1] != WHOLE_COLUMN);
            let mut sync_columns = std::mem::take(&mut self.sync_columns);
            sync_columns.clear();
            scene.with_terrain(|t| {
                sync_columns.reserve(keys.len());
                for &(key, _) in &keys {
                    sync_columns.push(t.column(key[0], key[2]).cloned());
                }
            });
            let (lowest, count) = self.range;
            for (&(key, flags), col) in keys.iter().zip(sync_columns.iter()) {
                if (lowest..lowest + count).contains(&key[1])
                    && (self.sections.contains_key(&key) || col.is_some())
                {
                    if let Some(e) = self.sections.get_mut(&key) {
                        if e.empty {
                            if Self::is_air_with(
                                self.table.as_deref(),
                                col.as_ref(),
                                (key[1] - lowest) as usize,
                            ) {
                                continue;
                            }
                            e.empty = false;
                        }
                        Self::mark_entry(
                            key,
                            e,
                            flags,
                            self.now,
                            self.sorted_for,
                            &mut self.dirty_count,
                            &mut self.dirty_keys,
                            &mut self.heap,
                            &mut self.urgent,
                        );
                    } else {
                        self.mark(key, flags);
                    }
                }
            }
            sync_columns.clear();
            self.sync_columns = sync_columns;
        }
        self.keys = keys;
        epoch_changed
    }

    fn rebuild_heap(&mut self, camera: SectionKey) {
        // Always clear `in_queue` on every section removed from the heap before any
        // early return; otherwise a section dropped from reach while queued would stay
        // `in_queue == true` after `heap` is emptied and never be re-enqueued on reach.
        for Reverse((_, key)) in self.heap.drain() {
            if let Some(e) = self.sections.get_mut(&key) {
                e.in_queue = false;
            }
        }
        let mut items = Vec::with_capacity(self.dirty_count);
        // Scan only `dirty_keys` rather than all ~15,000 sections in `self.sections`.
        let mut write = 0usize;
        for read in 0..self.dirty_keys.len() {
            let key = self.dirty_keys[read];
            let Some(e) = self.sections.get_mut(&key) else {
                continue;
            };
            if e.dirty != 0 && e.reached {
                if !e.meshing {
                    if !e.in_queue {
                        e.in_queue = true;
                        items.push(Reverse((distance(key, camera), key)));
                        self.dirty_keys[write] = key;
                        write += 1;
                    }
                } else {
                    self.dirty_keys[write] = key;
                    write += 1;
                }
            } else {
                e.listed = false;
            }
        }
        self.dirty_keys.truncate(write);
        self.heap = BinaryHeap::from(items);
        self.sorted_for = Some(camera);
    }

    /// The next section to mesh, pinned as the level is now: the player's own changes
    /// first, then the dirty section nearest `camera` (the section the camera is in).
    /// `None` when nothing can be meshed now.
    pub fn next_job(&mut self, scene: &Scene, camera: SectionKey) -> Option<Job> {
        loop {
            let (key, urgent) = match self.urgent.pop_front() {
                Some(key) => (key, true),
                None => {
                    if self.sorted_for != Some(camera) {
                        self.rebuild_heap(camera);
                    }
                    let Reverse((_, key)) = self.heap.pop()?;
                    (key, false)
                }
            };
            let Some(e) = self.sections.get_mut(&key) else {
                continue;
            };
            if urgent {
                e.urgent = false;
            } else {
                e.in_queue = false;
            }
            if e.dirty == 0 || e.meshing {
                continue;
            }
            // Nothing reaches it: it comes back into the order of work when something
            // does. The player's own change is meshed wherever it is.
            if !e.reached && !urgent {
                continue;
            }
            let counted = usize::from(e.reached);
            let first = e.stamp.is_none();
            let neighbourhood = if first {
                match scene.pin_if_surrounded(key) {
                    Ok(n) => n,
                    Err(waiting_on_neighbours) => {
                        e.dirty = 0;
                        e.since = None;
                        self.dirty_count -= counted;
                        if waiting_on_neighbours {
                            self.stats.waits_for_neighbours += 1;
                        }
                        continue;
                    }
                }
            } else {
                let Some(n) = scene.pin(key) else {
                    // Its chunk is gone; the key that says so is on its way.
                    e.dirty = 0;
                    e.since = None;
                    self.dirty_count -= counted;
                    continue;
                };
                n
            };
            for (cause, flag) in [
                dirty::BLOCKS,
                dirty::LIGHT,
                dirty::BIOMES,
                dirty::BLOCK_ENTITIES,
                dirty::NEIGHBOUR,
            ]
            .into_iter()
            .enumerate()
            {
                // A first mesh is that, whatever else has happened to the section.
                self.stats.causes[cause + 1] += u64::from(!first && e.dirty & flag != 0);
            }
            self.stats.causes[0] += u64::from(first);
            e.dirty = 0;
            self.dirty_count -= counted;
            e.meshing = true;
            e.own_job = urgent;
            let since = e.since.take().unwrap_or(self.now);
            e.in_flight = Some(since);
            self.stats.jobs += 1;
            self.stats.urgent_jobs += u64::from(urgent);
            return Some(Job {
                neighbourhood,
                urgent,
                first,
                since,
            });
        }
    }

    /// Whether a job's result may still be shown: the level is what it was made from,
    /// but for chunks around the section that have left meanwhile. A stale result's
    /// section is free for its next job at once, and dirty.
    pub fn accept(&mut self, scene: &Scene, stamp: &Stamp) -> bool {
        if stamp.epoch == self.epoch && scene.is_current_where_loaded(stamp) {
            return true;
        }
        self.stats.stale += 1;
        self.give_up(stamp.section);
        false
    }

    /// There may be room now for the mesh of a section whose last result found none
    /// ([`Self::keep`]): it is meshed again, if it is still there and not about to be.
    pub fn retry(&mut self, key: SectionKey) {
        if self
            .sections
            .get(&key)
            .is_some_and(|e| e.dirty == 0 && !e.meshing)
        {
            self.mark(key, dirty::BLOCKS);
        }
    }

    /// A job came to nothing (its result was stale, or could not be stored): the
    /// section is meshed again.
    pub fn give_up(&mut self, key: SectionKey) {
        if let Some(e) = self.sections.get_mut(&key) {
            e.meshing = false;
            // The change the job was for is still to be shown.
            if let Some(since) = e.in_flight.take() {
                e.since = Some(since);
            }
            let waiting = e.dirty != 0;
            // The player's own change goes first again, whether the job was for it or it
            // came while the job was out.
            let own = e.own_job || e.dirty & dirty::URGENT != 0;
            self.mark(key, dirty::BLOCKS | if own { dirty::URGENT } else { 0 });
            // It was left out of the order of work while its job was out.
            if waiting
                && let Some(camera) = self.sorted_for
                && let Some(e) = self.sections.get_mut(&key)
                && e.reached
                && !e.in_queue
            {
                e.in_queue = true;
                self.heap.push(Reverse((distance(key, camera), key)));
            }
        }
    }

    /// Puts a job's result in place: `mesh` (none: the section draws nothing) is what
    /// is drawn from now on. Returns the mesh it replaces. A result for a section that
    /// is no longer tracked is handed back as it came.
    pub fn install(&mut self, stamp: Stamp, mesh: Option<M>) -> Option<M> {
        self.install_with_bounds(stamp, mesh, [[0.0; 3]; 2])
    }

    /// Same as [`Self::install`], recording `bounds` into the compact hot culling array.
    pub fn install_with_bounds(
        &mut self,
        stamp: Stamp,
        mesh: Option<M>,
        bounds: [[f32; 3]; 2],
    ) -> Option<M> {
        let key = stamp.section;
        let Some(since) = self.settle(stamp) else {
            return mesh;
        };
        let e = self.sections.get_mut(&key).expect("a section just settled");
        let existing = e.mesh;
        let reached = e.reached;
        match (existing, mesh) {
            (Some(index), Some(mesh)) => {
                self.revision = self.revision.wrapping_add(1);
                self.cull.set_bounds(index as usize, bounds);
                Some(std::mem::replace(
                    &mut self.meshes[index as usize].mesh,
                    mesh,
                ))
            }
            (Some(index), None) => {
                e.mesh = None;
                Some(self.take_mesh(index))
            }
            (None, Some(mesh)) => {
                self.revision = self.revision.wrapping_add(1);
                let idx = self.meshes.len();
                e.mesh = Some(idx as u32);
                self.meshes.push(Slot {
                    key,
                    shown: reached,
                    since,
                    mesh,
                });
                self.cull.push(key, bounds);
                if reached {
                    let dst = self.shown_count;
                    self.shown_count += 1;
                    self.swap_slots(idx, dst);
                }
                None
            }
            (None, None) => None,
        }
    }

    /// A job's result that could not be put in place (there was no room for it): the
    /// section keeps the mesh it has, and is not meshed again for this state of the
    /// level, where it would only fail again, until there is room ([`Self::retry`]).
    pub fn keep(&mut self, stamp: Stamp) {
        self.settle(stamp);
    }

    /// Notes that a section's job came back, for `stamp`'s state of the level. Returns
    /// when the section's first result came; none for a section no longer tracked.
    fn settle(&mut self, stamp: Stamp) -> Option<Instant> {
        let now = self.now.at;
        let e = self.sections.get_mut(&stamp.section)?;
        let key = stamp.section;
        // A first result is one, with something to draw or without.
        let since = *e.first_at.get_or_insert(now);
        e.meshing = false;
        e.in_flight = None;
        // The stamp's place is kept from one mesh to the next.
        match &mut e.stamp {
            Some(kept) => **kept = stamp,
            None => e.stamp = Some(Box::new(stamp)),
        }
        if e.dirty & dirty::URGENT != 0 && !e.urgent {
            // As below, for the player's own change: its turn went by meanwhile.
            e.urgent = true;
            self.urgent.push_back(key);
        }
        if e.dirty != 0
            && e.reached
            && !e.in_queue
            && let Some(camera) = self.sorted_for
        {
            // It changed again meanwhile, and was left out of the order of work while
            // its job was out.
            e.in_queue = true;
            self.heap.push(Reverse((distance(key, camera), key)));
        }
        Some(since)
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{self, World};
    use super::*;

    const CAMERA: SectionKey = [0, 0, 0];

    /// Runs every job there is, storing the section's key as its mesh.
    fn mesh_all(t: &mut Tracker<SectionKey>, world: &World) -> Vec<SectionKey> {
        let mut done = Vec::new();
        while let Some(job) = t.next_job(&world.scene, CAMERA) {
            let stamp = job.neighbourhood.stamp().clone();
            assert!(t.accept(&world.scene, &stamp));
            // A section meshed again replaces its own mesh.
            let old = t.install(stamp, Some(job.neighbourhood.section()));
            assert!(old.is_none() || old == Some(job.neighbourhood.section()));
            done.push(job.neighbourhood.section());
        }
        done
    }

    fn block(world: &World) -> (i32, i32, i32) {
        let _ = world;
        (3, 3, 3)
    }

    fn surrounded() -> Vec<(i32, i32)> {
        (-1..=1)
            .flat_map(|z| (-1..=1).map(move |x| (x, z)))
            .collect()
    }

    #[test]
    fn a_chunk_is_meshed_once_the_chunks_around_it_are_there() {
        let mut world = World::new(&[(0, 0)]);
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        // Its four sections are known and wait for the neighbours.
        assert_eq!(t.counts(), (4, 0, 4));
        assert!(t.next_job(&world.scene, CAMERA).is_none());
        assert_eq!(t.counts(), (4, 0, 0));
        assert_eq!(t.stats().waits_for_neighbours, 4);
        // Seven neighbours are not enough; the eighth is.
        for (x, z) in surrounded()
            .into_iter()
            .filter(|c| *c != (0, 0) && *c != (1, 1))
        {
            world.load(x, z);
        }
        world.publish();
        t.sync(&world.scene, &mut removed);
        assert!(t.next_job(&world.scene, CAMERA).is_none());
        world.load(1, 1);
        world.publish();
        t.sync(&world.scene, &mut removed);
        let done = mesh_all(&mut t, &world);
        // Only the middle chunk has all its neighbours: its four sections, the nearest
        // to the camera's first.
        assert_eq!(done.len(), 4);
        assert!(done.iter().all(|k| (k[0], k[2]) == (0, 0)));
        assert_eq!(done[0], [0, 0, 0]);
        assert_eq!(t.counts().1, 4);
        assert!(removed.is_empty());
    }

    #[test]
    fn a_change_is_meshed_again_with_its_neighbours_and_the_players_own_first() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        mesh_all(&mut t, &world);
        assert!(t.next_job(&world.scene, CAMERA).is_none());

        // The first block of an empty section: that section, and the sections around it
        // that get light planes for it.
        let (x, y, z) = block(&world);
        world.set(x, y, z, testing::stone());
        world.publish();
        t.sync(&world.scene, &mut removed);
        assert!(mesh_all(&mut t, &world).contains(&[0, 0, 0]));

        // Another block inside the section: that section alone.
        world.set(x + 1, y, z, testing::stone());
        world.publish();
        t.sync(&world.scene, &mut removed);
        assert_eq!(mesh_all(&mut t, &world), vec![[0, 0, 0]]);

        // A block in a section's corner: the sections it touches too, of which only the
        // middle chunk's have a mesh to bring up to date (the others still wait for
        // their own neighbours and are not meshed for it).
        world.set(0, 0, 0, testing::stone());
        world.publish();
        t.sync(&world.scene, &mut removed);
        let done = mesh_all(&mut t, &world);
        assert!(done.contains(&[0, 0, 0]) && done.contains(&[0, -1, 0]));
        assert!(done.iter().all(|k| (k[0], k[2]) == (0, 0)));
        assert!(removed.is_empty());
    }

    #[test]
    fn a_result_made_from_an_older_level_is_thrown_away() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        let job = t.next_job(&world.scene, CAMERA).unwrap();
        assert_eq!(job.neighbourhood.section(), [0, 0, 0]);
        // The level changes while the job runs.
        world.set(1, 1, 1, testing::stone());
        world.publish();
        t.sync(&world.scene, &mut removed);
        // No second job for the section while the first is out.
        let others = mesh_all(&mut t, &world);
        assert!(!others.contains(&[0, 0, 0]));
        let stamp = job.neighbourhood.stamp().clone();
        assert!(!t.accept(&world.scene, &stamp));
        assert_eq!(t.stats().stale, 1);
        // It is meshed again, from the level as it is now.
        assert_eq!(mesh_all(&mut t, &world), vec![[0, 0, 0]]);
    }

    #[test]
    fn a_result_that_found_no_room_leaves_the_section_its_mesh() {
        let mut world = World::new(&surrounded());
        let (x, y, z) = block(&world);
        world.set(x, y, z, testing::stone());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        mesh_all(&mut t, &world);
        let drawn =
            |t: &Tracker<SectionKey>| t.meshes().find(|(k, _)| *k == [0, 0, 0]).map(|m| *m.1);
        assert_eq!(drawn(&t), Some([0, 0, 0]));
        // A change, whose mesh finds no room in the pool.
        let changed = |world: &mut World, t: &mut Tracker<SectionKey>, x| {
            world.set(x, y, z, testing::stone());
            world.publish();
            t.sync(&world.scene, &mut Vec::new());
            let job = t.next_job(&world.scene, CAMERA).unwrap();
            assert_eq!(job.neighbourhood.section(), [0, 0, 0]);
            let stamp = job.neighbourhood.stamp().clone();
            assert!(t.accept(&world.scene, &stamp));
            stamp
        };
        let stamp = changed(&mut world, &mut t, x + 1);
        t.keep(stamp);
        // The section draws what it drew, and is not meshed again for the same level.
        assert_eq!(drawn(&t), Some([0, 0, 0]));
        assert!(t.next_job(&world.scene, CAMERA).is_none());
        // Once there may be room it is, for the level as it is.
        t.retry([0, 0, 0]);
        let job = t.next_job(&world.scene, CAMERA).unwrap();
        assert_eq!(job.neighbourhood.section(), [0, 0, 0]);
        t.keep(job.neighbourhood.stamp().clone());
        assert!(t.next_job(&world.scene, CAMERA).is_none());
        // (One that is not there is not made up.)
        t.retry([50, 0, 50]);
        assert!(t.next_job(&world.scene, CAMERA).is_none());
        // The next mesh that is placed hands the old one back, to let go of its ranges.
        let stamp = changed(&mut world, &mut t, x + 2);
        assert_eq!(t.install(stamp, Some([7, 7, 7])), Some([0, 0, 0]));
        assert_eq!(drawn(&t), Some([7, 7, 7]));
        // As does the chunk leaving, after another failure.
        let stamp = changed(&mut world, &mut t, x + 3);
        t.keep(stamp);
        world.level.forget_chunk(0, 0);
        world.publish();
        t.sync(&world.scene, &mut removed);
        assert!(removed.contains(&[7, 7, 7]));
        assert_eq!(drawn(&t), None);
    }

    #[test]
    fn a_chunk_that_leaves_takes_its_meshes_at_once() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        mesh_all(&mut t, &world);
        world.level.forget_chunk(0, 0);
        world.publish();
        t.sync(&world.scene, &mut removed);
        removed.sort_unstable();
        assert_eq!(removed, vec![[0, -1, 0], [0, 0, 0], [0, 1, 0], [0, 2, 0]]);
        assert_eq!(t.counts().1, 0);
        assert_eq!(t.meshes().count(), 0);
        // What had a mesh is remembered, until it is far away or the level is another.
        assert!(t.was_meshed([0, 1, 0]) && t.meshed_since([0, 1, 0]).is_none());
        assert!(!t.was_meshed([0, 9, 0]) && !t.was_meshed([1, 1, 0]));
        // It comes back as another chunk: meshed anew.
        removed.clear();
        world.load(0, 0);
        world.publish();
        t.sync(&world.scene, &mut removed);
        assert!(t.was_meshed([0, 1, 0]));
        assert_eq!(mesh_all(&mut t, &world).len(), 4);
        assert!(removed.is_empty());
        // Respawned where it is the player finds it again; one that has been out of sight
        // of it does not.
        t.forget_left([-8, 0, 8], 8);
        assert!(t.was_meshed([0, 1, 0]));
        t.forget_left([0, 0, 9], 8);
        t.forget_left([0, 0, 0], 8);
        assert!(!t.was_meshed([0, 1, 0]));
    }

    /// Since when a section has been there to draw, if it has a mesh.
    fn since(t: &Tracker<SectionKey>, key: SectionKey) -> Option<Instant> {
        t.meshes_since()
            .find(|(k, ..)| *k == key)
            .map(|(.., at)| at)
    }

    #[test]
    fn a_section_fades_from_its_first_result_whatever_is_meshed_there_later() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        let start = Instant::now();
        let at = |ms: u64| Since {
            at: start + std::time::Duration::from_millis(ms),
            frame: ms,
        };
        t.set_clock(at(100));
        t.sync(&world.scene, &mut removed);
        // The camera's section gets a result with nothing to draw, the others meshes.
        let job = t.next_job(&world.scene, CAMERA).unwrap();
        assert_eq!(job.neighbourhood.section(), [0, 0, 0]);
        assert!(t.install(job.neighbourhood.stamp().clone(), None).is_none());
        assert_eq!(since(&t, [0, 0, 0]), None);
        t.set_clock(at(200));
        mesh_all(&mut t, &world);
        assert_eq!(since(&t, [0, 1, 0]), Some(at(200).at));
        // Meshed again later, each counts from its first result: the one that had
        // nothing to draw too.
        t.set_clock(at(900));
        world.set(1, 1, 1, testing::stone());
        world.set(1, 17, 1, testing::stone());
        world.publish();
        t.sync(&world.scene, &mut removed);
        let again = mesh_all(&mut t, &world);
        assert!(again.contains(&[0, 0, 0]) && again.contains(&[0, 1, 0]));
        assert_eq!(since(&t, [0, 0, 0]), Some(at(100).at));
        assert_eq!(since(&t, [0, 1, 0]), Some(at(200).at));
        // A chunk that left and came back fades in anew.
        world.level.forget_chunk(0, 0);
        world.publish();
        t.sync(&world.scene, &mut removed);
        world.load(0, 0);
        world.publish();
        t.set_clock(at(5000));
        t.sync(&world.scene, &mut removed);
        mesh_all(&mut t, &world);
        assert_eq!(since(&t, [0, 0, 0]), Some(at(5000).at));
    }

    #[test]
    fn a_section_of_air_counts_from_when_it_was_found_to_be_air() {
        let mut world = World::new(&surrounded());
        let mut c = Culled::new([0, 0, 0]);
        let start = Instant::now();
        let at = |ms: u64| Since {
            at: start + std::time::Duration::from_millis(ms),
            frame: ms,
        };
        c.t.set_clock(at(100));
        c.sync(&mut world);
        c.mesh_all(&world);
        assert_eq!(since(&c.t, [0, 0, 0]), None);
        // Its first block, much later: the section has been there all along, and the
        // block is not faded in.
        c.t.set_clock(at(4000));
        let (x, y, z) = block(&world);
        world.set(x, y, z, testing::stone());
        c.sync(&mut world);
        assert!(c.mesh_all(&world).contains(&[0, 0, 0]));
        assert_eq!(since(&c.t, [0, 0, 0]), Some(at(100).at));
    }

    #[test]
    fn a_chunk_leaving_next_door_is_no_reason_to_mesh_again_but_its_return_is() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        assert_eq!(mesh_all(&mut t, &world).len(), 4);
        let jobs = t.stats().jobs;
        // The chunk to the east leaves: the meshes made with it stay as they are.
        world.level.forget_chunk(1, 0);
        world.publish();
        t.sync(&world.scene, &mut removed);
        assert!(mesh_all(&mut t, &world).is_empty());
        assert_eq!((t.stats().jobs, t.counts().1), (jobs, 4));
        // A result that was on its way when the chunk left is still good.
        world.set(3, 3, 3, 1);
        world.publish();
        t.sync(&world.scene, &mut removed);
        let job = t.next_job(&world.scene, CAMERA).unwrap();
        world.level.forget_chunk(-1, 0);
        world.publish();
        t.sync(&world.scene, &mut removed);
        let stamp = job.neighbourhood.stamp().clone();
        assert!(t.accept(&world.scene, &stamp));
        t.install(stamp, Some([0, 0, 0]));
        assert_eq!(t.stats().stale, 0);
        mesh_all(&mut t, &world);
        // The eastern chunk comes back, which is another load of it: what was made
        // with the one before is made again.
        let jobs = t.stats().jobs;
        world.load(1, 0);
        world.publish();
        t.sync(&world.scene, &mut removed);
        let again = mesh_all(&mut t, &world);
        assert_eq!(again.len(), 4, "{again:?}");
        assert_eq!(t.stats().jobs, jobs + 4);
        assert!(removed.is_empty());
    }

    #[test]
    fn the_meshes_to_draw_stay_those_of_the_sections_that_have_one() {
        let chunks: Vec<(i32, i32)> = (-2..=2)
            .flat_map(|z| (-2..=2).map(move |x| (x, z)))
            .collect();
        let mut world = World::new(&chunks);
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        // The nine chunks in the middle have all their neighbours.
        assert_eq!(mesh_all(&mut t, &world).len(), 9 * 4);
        let drawn = |t: &Tracker<SectionKey>| {
            let mut keys: Vec<SectionKey> = t
                .meshes()
                .map(|(key, mesh)| {
                    assert_eq!(key, *mesh, "a mesh under another section's key");
                    key
                })
                .collect();
            keys.sort_unstable();
            keys
        };
        assert_eq!(drawn(&t).len(), 36);
        // Chunks leave from the middle of the list, one by one; a section's mesh goes
        // for nothing to draw; another comes back.
        for (gone, left) in [((0, 0), 32), ((-1, 1), 28), ((1, -1), 24)] {
            world.level.forget_chunk(gone.0, gone.1);
            world.publish();
            t.sync(&world.scene, &mut removed);
            let keys = drawn(&t);
            assert_eq!(keys.len(), left);
            assert!(keys.iter().all(|k| (k[0], k[2]) != gone));
            assert_eq!(t.counts().1, left);
        }
        assert_eq!(removed.len(), 12);
        // (Whatever the leaving chunks changed in the light next to them.)
        mesh_all(&mut t, &world);
        assert_eq!(drawn(&t).len(), 24);
        world.set(-13, 3, -13, 1);
        world.publish();
        t.sync(&world.scene, &mut removed);
        // The changed section's job, among whatever else the change made dirty (light
        // reaches further than the block).
        let job = loop {
            let job = t.next_job(&world.scene, CAMERA).unwrap();
            if job.neighbourhood.section() == [-1, 0, -1] {
                break job;
            }
            let stamp = job.neighbourhood.stamp().clone();
            t.install(stamp, Some(job.neighbourhood.section()));
        };
        let stamp = job.neighbourhood.stamp().clone();
        assert!(!job.first);
        assert_eq!(t.install(stamp, None), Some([-1, 0, -1]));
        let keys = drawn(&t);
        assert_eq!(keys.len(), 23);
        assert!(!keys.contains(&[-1, 0, -1]));
        // Why the jobs were handed out: 36 first meshes, and a changed block.
        let causes = t.stats().causes;
        assert_eq!(causes[0], 36);
        assert!(causes[1] >= 1);
    }

    #[test]
    fn a_section_that_drew_nothing_for_a_while_is_given_a_place_of_its_own() {
        let chunks: Vec<(i32, i32)> = (-2..=2)
            .flat_map(|z| (-2..=2).map(move |x| (x, z)))
            .collect();
        let mut world = World::new(&chunks);
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        assert_eq!(mesh_all(&mut t, &world).len(), 9 * 4);
        let drawn = |t: &Tracker<SectionKey>| {
            let mut keys: Vec<SectionKey> = t
                .meshes()
                .map(|(key, mesh)| {
                    assert_eq!(key, *mesh, "a mesh under another section's key");
                    key
                })
                .collect();
            keys.sort_unstable();
            keys
        };
        // A change in a section, and the result of meshing it again: `mesh`, or nothing
        // to draw. Whatever else the change made dirty is meshed as it was.
        let mut change = |t: &mut Tracker<SectionKey>, block: [i32; 3], state: u32, draws: bool| {
            let section = [block[0] >> 4, block[1] >> 4, block[2] >> 4];
            world.set(block[0], block[1], block[2], state);
            world.publish();
            t.sync(&world.scene, &mut removed);
            let mut old = None;
            while let Some(job) = t.next_job(&world.scene, CAMERA) {
                let key = job.neighbourhood.section();
                let stamp = job.neighbourhood.stamp().clone();
                if key == section {
                    old = Some(t.install(stamp, draws.then_some(key)));
                } else {
                    t.install(stamp, Some(key));
                }
            }
            old.expect("the changed section was meshed again")
        };
        // Sections all over the list of meshes stop drawing, one after another: each
        // time a mesh from the end of the list takes the freed place.
        let sections = [
            [-13, 3, -13],
            [3, 3, 3],
            [-13, 3, 3],
            [3, 3, -13],
            [19, 3, 19],
        ];
        for (i, block) in sections.into_iter().enumerate() {
            let section = [block[0] >> 4, block[1] >> 4, block[2] >> 4];
            assert_eq!(change(&mut t, block, 1, false), Some(section));
            let keys = drawn(&t);
            assert_eq!(keys.len(), 35 - i);
            assert!(!keys.contains(&section));
            assert_eq!(t.counts().1, 35 - i);
        }
        // And draw again: each gets a place of its own, and replaces no mesh, least of
        // all another section's.
        for (i, block) in sections.into_iter().enumerate() {
            let section = [block[0] >> 4, block[1] >> 4, block[2] >> 4];
            assert_eq!(change(&mut t, block, 0, true), None, "{section:?}");
            let keys = drawn(&t);
            assert_eq!(keys.len(), 32 + i);
            assert!(keys.contains(&section));
        }
        // A section that stopped drawing and whose chunk then leaves takes nothing with it.
        assert_eq!(change(&mut t, [3, 3, 3], 1, false), Some([0, 0, 0]));
        removed.clear();
        world.level.forget_chunk(0, 0);
        world.publish();
        t.sync(&world.scene, &mut removed);
        removed.sort_unstable();
        assert_eq!(removed, vec![[0, -1, 0], [0, 1, 0], [0, 2, 0]]);
        assert!(drawn(&t).iter().all(|k| (k[0], k[2]) != (0, 0)));
    }

    #[test]
    fn a_job_says_since_when_its_change_was_known() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        let at = Instant::now();
        t.set_clock(Since { at, frame: 7 });
        t.sync(&world.scene, &mut removed);
        t.set_clock(Since { at, frame: 9 });
        let job = t.next_job(&world.scene, CAMERA).unwrap();
        assert!(job.first);
        assert_eq!(job.since.frame, 7, "known since the frame it was taken in");
        let stamp = job.neighbourhood.stamp().clone();
        // The level changes under the job: its result is thrown away, and the next job
        // for the section still counts from the first change.
        world.set(3, job.neighbourhood.section()[1] * 16 + 3, 3, 1);
        world.publish();
        t.set_clock(Since { at, frame: 12 });
        t.sync(&world.scene, &mut removed);
        assert!(!t.accept(&world.scene, &stamp));
        let key = stamp.section;
        let again = loop {
            let job = t.next_job(&world.scene, CAMERA).unwrap();
            if job.neighbourhood.section() == key {
                break job;
            }
        };
        assert_eq!(again.since.frame, 7);
        // Once shown, a later change counts from when it came.
        let stamp = again.neighbourhood.stamp().clone();
        t.install(stamp, Some(key));
        world.set(3, key[1] * 16 + 4, 3, 1);
        world.publish();
        t.set_clock(Since { at, frame: 20 });
        t.sync(&world.scene, &mut removed);
        let later = loop {
            let job = t.next_job(&world.scene, CAMERA).unwrap();
            if job.neighbourhood.section() == key {
                break job;
            }
        };
        assert_eq!((later.since.frame, later.first), (20, false));
    }

    /// A resource reload: a fresh tracker over the same level finds nothing to mesh
    /// unless it is told to compare everything, and then meshes every loaded section.
    #[test]
    fn a_rescan_asked_for_meshes_the_same_level_again() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        assert_eq!(mesh_all(&mut t, &world).len(), 4);
        // What a reload does: everything forgotten, the same level kept.
        let mut fresh: Tracker<SectionKey> = Tracker::new();
        fresh.sync(&world.scene, &mut removed);
        assert!(mesh_all(&mut fresh, &world).is_empty());
        let mut fresh: Tracker<SectionKey> = Tracker::new();
        fresh.rescan_next();
        fresh.sync(&world.scene, &mut removed);
        assert_eq!(mesh_all(&mut fresh, &world).len(), 4);
        // Once: the next sync takes in changes only.
        fresh.sync(&world.scene, &mut removed);
        assert!(mesh_all(&mut fresh, &world).is_empty());
    }

    /// The player leaves a server, or is transferred: the next session's level has the
    /// same chunks at the same places, and nothing of the level before stands in it.
    #[test]
    fn another_sessions_first_level_empties_the_tracker() {
        let mut world = World::new(&surrounded());
        world.set(1, 1, 1, testing::stone());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        assert!(t.sync(&world.scene, &mut removed));
        mesh_all(&mut t, &world);
        let meshes = t.meshes().count();
        assert!(meshes > 0 && removed.is_empty());

        let mut other = World::new(&surrounded());
        other.publish();
        assert!(t.sync(&other.scene, &mut removed), "another level");
        assert_eq!(removed.len(), meshes);
        assert_eq!(t.meshes().count(), 0);
    }

    #[test]
    fn a_new_level_empties_the_tracker_and_a_rescan_finds_what_keys_missed() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        mesh_all(&mut t, &world);
        assert_eq!(t.stats().epochs, 1);

        // A job is out when the player changes dimension.
        world.set(1, 1, 1, testing::stone());
        world.publish();
        t.sync(&world.scene, &mut removed);
        let job = t.next_job(&world.scene, CAMERA).unwrap();
        world
            .publisher
            .begin_level(ruthenium_sim::scene::Dims::of(&world.level));
        t.sync(&world.scene, &mut removed);
        assert_eq!(removed.len(), 4);
        assert_eq!(t.counts(), (0, 0, 0));
        assert_eq!(t.stats().epochs, 2);
        // Its result is of the old level.
        let stamp = job.neighbourhood.stamp().clone();
        assert!(!t.accept(&world.scene, &stamp));
        assert_eq!(t.install(stamp, Some([9, 9, 9])), Some([9, 9, 9]));
        assert_eq!(t.meshes().count(), 0);

        // A queue too small for a burst of changes: everything is compared again and
        // exactly the changed sections are found.
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        mesh_all(&mut t, &world);
        let before = t.stats().rescans;
        let (publisher, scene) = Scene::new(2);
        world.publisher = publisher;
        world.scene = scene;
        world.level.track_changes(4096);
        world
            .publisher
            .begin_level(ruthenium_sim::scene::Dims::of(&world.level));
        world.set(3, 3, 3, testing::stone());
        world.set(3, 20, 3, testing::stone());
        world.set(3, 36, 3, testing::stone());
        world.publish();
        removed.clear();
        t.sync(&world.scene, &mut removed);
        assert!(t.stats().rescans > before);
        // (The new scene is another level to the tracker: everything is meshed anew.)
        let done = mesh_all(&mut t, &world);
        assert_eq!(done.len(), 4);
    }

    #[test]
    fn the_nearest_dirty_section_comes_first_and_urgent_ones_before_it() {
        let chunks: Vec<(i32, i32)> = (-1..=4)
            .flat_map(|z| (-1..=1).map(move |x| (x, z)))
            .collect();
        let mut world = World::new(&chunks);
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        // Seen from the chunk at z 3, its sections come before those at z 0.
        let first = t.next_job(&world.scene, [0, 0, 3]).unwrap();
        assert_eq!(first.neighbourhood.section(), [0, 0, 3]);
        assert!(!first.urgent);
        let stamp = first.neighbourhood.stamp().clone();
        t.install(stamp, None);
        let mut order = Vec::new();
        while let Some(job) = t.next_job(&world.scene, [0, 0, 3]) {
            order.push(job.neighbourhood.section());
            t.install(job.neighbourhood.stamp().clone(), None);
        }
        let at = |k: SectionKey| order.iter().position(|o| *o == k).unwrap();
        assert!(at([0, 0, 2]) < at([0, 0, 0]));
        assert!(at([0, 1, 3]) < at([0, 0, 1]));
        assert_eq!(t.stats().urgent_jobs, 0);
        // An empty mesh is a mesh: nothing is dirty any more, and nothing is drawn.
        assert_eq!(t.counts().2, 0);
        assert_eq!(t.meshes().count(), 0);
    }

    use super::super::mesher::{MeshOptions, Mesher};
    use super::super::tint::BiomeTints;
    use super::super::visibility::{Batch, Camera, Graph};

    /// A tracker with cave culling and its graph, which answers at once.
    struct Culled {
        t: Tracker<SectionKey>,
        graph: Graph,
        mesher: Mesher,
        seq: u64,
        camera: SectionKey,
        removed: Vec<SectionKey>,
    }

    impl Culled {
        fn new(camera: SectionKey) -> Culled {
            let table = testing::table();
            let mut t = Tracker::culled(table.clone());
            t.set_batch(1);
            Culled {
                t,
                graph: Graph::new(),
                mesher: Mesher::new(table),
                seq: 0,
                camera,
                removed: Vec::new(),
            }
        }

        /// Sends the graph what the tracker has for it and takes in its answer.
        fn tell(&mut self) {
            self.seq += 1;
            self.graph.take(Batch {
                seq: self.seq,
                camera: Camera {
                    position: self.camera.map(|s| f64::from(s * 16) + 8.5),
                    smart: true,
                    view_distance: 8,
                },
                events: self.t.take_events(),
            });
            let delta = self.graph.settle();
            self.t.reach(&delta);
            self.t.set_batch(self.seq + 1);
        }

        /// Publishes the level and takes in what changed.
        fn sync(&mut self, world: &mut World) {
            world.publish();
            self.t.sync(&world.scene, &mut self.removed);
            self.tell();
        }

        /// Runs jobs, really meshing, until there are none: each result's connectivity
        /// goes to the graph as its mesh is on its way and again as it is drawn.
        fn mesh_all(&mut self, world: &World) -> Vec<SectionKey> {
            let options = MeshOptions {
                shades: [1.0; 6],
                smooth_lighting: true,
                biome_blend: 2,
                cutout_leaves: true,
                greedy_merge: false,
                group_diagonals: false,
            };
            let mut done = Vec::new();
            while let Some(job) = self.t.next_job(&world.scene, self.camera) {
                let key = job.neighbourhood.section();
                let mesh = self
                    .mesher
                    .mesh(&job.neighbourhood, &options, &BiomeTints::default());
                let stamp = job.neighbourhood.stamp().clone();
                assert!(self.t.accept(&world.scene, &stamp));
                self.t.connect(key, mesh.connectivity, false);
                self.tell();
                self.t.install(stamp, (mesh.quads() > 0).then_some(key));
                self.t.connect(key, mesh.connectivity, true);
                self.tell();
                done.push(key);
            }
            done.sort_unstable();
            done
        }

        fn drawn(&self) -> Vec<SectionKey> {
            let mut keys: Vec<SectionKey> = self.t.meshes().map(|(k, _)| k).collect();
            keys.sort_unstable();
            keys
        }
    }

    fn fill(world: &mut World, section: SectionKey, state: u32) {
        for y in 0..16 {
            for z in 0..16 {
                for x in 0..16 {
                    world.set(
                        section[0] * 16 + x,
                        section[1] * 16 + y,
                        section[2] * 16 + z,
                        state,
                    );
                }
            }
        }
    }

    /// Five by five chunks; in the middle three by three, a layer of stone sections at
    /// section y 0 with a block in each section under it.
    fn roofed() -> (World, Vec<SectionKey>, Vec<SectionKey>) {
        let chunks: Vec<(i32, i32)> = (-2..=2)
            .flat_map(|z| (-2..=2).map(move |x| (x, z)))
            .collect();
        let mut world = World::new(&chunks);
        let (mut roof, mut under) = (Vec::new(), Vec::new());
        for z in -1..=1 {
            for x in -1..=1 {
                fill(&mut world, [x, 0, z], testing::stone());
                world.set(x * 16 + 5, -10, z * 16 + 5, testing::stone());
                roof.push([x, 0, z]);
                under.push([x, -1, z]);
            }
        }
        roof.sort_unstable();
        under.sort_unstable();
        (world, roof, under)
    }

    #[test]
    fn air_needs_no_mesh_and_lets_the_camera_see_everything() {
        let mut world = World::new(&surrounded());
        let mut c = Culled::new([0, 1, 0]);
        c.sync(&mut world);
        // Nothing to mesh, and everything loaded is reached.
        assert!(c.mesh_all(&world).is_empty());
        assert_eq!(c.t.counts(), (36, 0, 0));
        assert_eq!(c.t.reached(), 36);
        assert_eq!(c.t.stats().jobs, 0);
        // Its first block gives a section a mesh; light changing around it in sections
        // that are still air gives them none.
        world.set(3, 3, 3, testing::stone());
        c.sync(&mut world);
        assert_eq!(c.mesh_all(&world), vec![[0, 0, 0]]);
        assert_eq!(c.drawn(), vec![[0, 0, 0]]);
        // The block goes again: the section's mesh does too.
        world.set(3, 3, 3, 0);
        c.sync(&mut world);
        assert_eq!(c.mesh_all(&world), vec![[0, 0, 0]]);
        assert!(c.drawn().is_empty());
        assert_eq!(c.t.reached(), 36);
        // A chunk sent again with nothing in it where a mesh was: the mesh goes at
        // once, with no job.
        world.set(3, 3, 3, testing::stone());
        c.sync(&mut world);
        c.mesh_all(&world);
        assert_eq!(c.drawn(), vec![[0, 0, 0]]);
        let jobs = c.t.stats().jobs;
        assert!(c.removed.is_empty());
        world.load(0, 0);
        c.sync(&mut world);
        assert_eq!(c.removed, vec![[0, 0, 0]]);
        assert!(c.mesh_all(&world).is_empty() && c.drawn().is_empty());
        assert_eq!((c.t.stats().jobs, c.t.reached()), (jobs, 36));
    }

    #[test]
    fn what_a_solid_layer_hides_is_not_meshed_until_it_opens() {
        let (mut world, roof, under) = roofed();
        let mut c = Culled::new([0, 1, 0]);
        c.sync(&mut world);
        // The roof is seen from above and meshed; under it nothing is reached, from
        // the sides neither (the walk would have to turn back).
        assert_eq!(c.mesh_all(&world), roof);
        assert_eq!(c.drawn(), roof);
        assert_eq!(c.t.counts().2, 0, "nothing reached waits for a mesh");
        // The same world without culling meshes what is under it too.
        let (mut same, ..) = roofed();
        same.publish();
        let mut plain: Tracker<SectionKey> = Tracker::new();
        plain.sync(&same.scene, &mut Vec::new());
        let all = mesh_all(&mut plain, &same);
        assert!(under.iter().all(|k| all.contains(k)));

        // A change under the roof waits, dirty.
        let at = Instant::now();
        c.t.set_clock(Since { at, frame: 3 });
        world.set(21, -12, 5, testing::stone());
        c.sync(&mut world);
        assert!(c.mesh_all(&world).is_empty());
        assert_eq!(c.t.counts().2, 0);
        // It counts as waiting to be shown from the moment it is reached.
        c.t.set_clock(Since { at, frame: 40 });

        // A shaft through the roof's middle section: what is under it is reached from
        // there on, and meshed.
        for y in 0..16 {
            world.set(8, y, 8, 0);
        }
        c.sync(&mut world);
        let shaft = c.t.next_job(&world.scene, c.camera).unwrap();
        assert_eq!(shaft.neighbourhood.section(), [0, 0, 0]);
        let mesh = c.mesher.mesh(
            &shaft.neighbourhood,
            &MeshOptions {
                shades: [1.0; 6],
                smooth_lighting: true,
                biome_blend: 2,
                cutout_leaves: true,
                greedy_merge: false,
                group_diagonals: false,
            },
            &BiomeTints::default(),
        );
        c.t.set_clock(Since { at, frame: 41 });
        c.t.connect([0, 0, 0], mesh.connectivity, false);
        c.tell();
        c.t.install(shaft.neighbourhood.stamp().clone(), Some([0, 0, 0]));
        // The section right under the shaft, known to wait since it was reached; the
        // others follow when its mesh says what it connects.
        let below = c.t.next_job(&world.scene, c.camera).unwrap();
        assert_eq!(below.neighbourhood.section(), [0, -1, 0]);
        assert_eq!((below.first, below.since.frame), (true, 41));
        assert!(c.t.next_job(&world.scene, c.camera).is_none());
        c.t.give_up([0, -1, 0]);
        assert_eq!(c.mesh_all(&world), under);
        let mut both = [roof.clone(), under.clone()].concat();
        both.sort_unstable();
        assert_eq!(c.drawn(), both);

        // The shaft is filled again: the meshes under the roof stay, and are not drawn.
        for y in 0..16 {
            world.set(8, y, 8, testing::stone());
        }
        c.sync(&mut world);
        assert_eq!(c.mesh_all(&world), vec![[0, 0, 0]]);
        assert_eq!(c.drawn(), roof);
        assert_eq!(c.t.counts().1, 18);
        assert_eq!(c.t.all_meshes().count(), 18);
        assert!(c.removed.is_empty());
    }

    #[test]
    fn a_new_mesh_opens_at_once_and_closes_when_it_is_drawn() {
        let (mut world, _, under) = roofed();
        let mut c = Culled::new([0, 1, 0]);
        c.sync(&mut world);
        c.mesh_all(&world);
        let reached = c.t.reached();
        // The shaft, step by step: the result alone, not yet drawn, lets the walk go on.
        for y in 0..16 {
            world.set(8, y, 8, 0);
        }
        c.sync(&mut world);
        let job = c.t.next_job(&world.scene, c.camera).unwrap();
        assert_eq!(job.neighbourhood.section(), [0, 0, 0]);
        let open = c
            .mesher
            .mesh(
                &job.neighbourhood,
                &MeshOptions {
                    shades: [1.0; 6],
                    smooth_lighting: true,
                    biome_blend: 2,
                    cutout_leaves: true,
                    greedy_merge: false,
                    group_diagonals: false,
                },
                &BiomeTints::default(),
            )
            .connectivity;
        assert!(open.sees(0, 1));
        c.t.connect([0, 0, 0], open, false);
        c.tell();
        assert!(c.t.reached() > reached);
        c.t.install(job.neighbourhood.stamp().clone(), Some([0, 0, 0]));
        c.t.connect([0, 0, 0], open, true);
        c.tell();
        c.mesh_all(&world);
        let opened = c.t.reached();
        // Filled again: until the new mesh is drawn, the old one's shaft stays open.
        for y in 0..16 {
            world.set(8, y, 8, testing::stone());
        }
        c.sync(&mut world);
        let job = c.t.next_job(&world.scene, c.camera).unwrap();
        c.t.connect([0, 0, 0], Connectivity::NONE, false);
        c.tell();
        assert_eq!(c.t.reached(), opened);
        c.t.install(job.neighbourhood.stamp().clone(), Some([0, 0, 0]));
        c.t.connect([0, 0, 0], Connectivity::NONE, true);
        c.tell();
        assert_eq!(c.t.reached(), reached);
        assert!(under.iter().all(|k| !c.drawn().contains(k)));
    }

    #[test]
    fn the_players_own_change_is_meshed_where_nothing_reaches_it() {
        let (mut world, _, under) = roofed();
        let mut c = Culled::new([0, 1, 0]);
        c.sync(&mut world);
        c.mesh_all(&world);
        c.t.mark(under[4], dirty::BLOCKS | dirty::URGENT);
        let job = c.t.next_job(&world.scene, c.camera).unwrap();
        assert!(job.urgent);
        assert_eq!(job.neighbourhood.section(), under[4]);
        // It was never counted as waiting: nothing reached waited.
        assert_eq!(c.t.counts().2, 0);
    }

    #[test]
    fn the_players_own_change_goes_first_after_a_job_that_was_out() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        mesh_all(&mut t, &world);
        let far = [0, 2, 0];
        let job_out = |t: &mut Tracker<SectionKey>, world: &World| {
            t.mark(far, dirty::BLOCKS);
            let job = t.next_job(&world.scene, CAMERA).unwrap();
            assert_eq!((job.neighbourhood.section(), job.urgent), (far, false));
            // The player changes the section while its job is out, and a nearer one
            // changes too.
            t.mark(far, dirty::BLOCKS | dirty::URGENT);
            t.mark([0, 0, 0], dirty::LIGHT);
            job
        };
        let own_first = |t: &mut Tracker<SectionKey>, world: &World| {
            let job = t.next_job(&world.scene, CAMERA).unwrap();
            assert_eq!((job.neighbourhood.section(), job.urgent), (far, true));
            job
        };
        let finish = |t: &mut Tracker<SectionKey>, world: &World, job: Job| {
            t.install(job.neighbourhood.stamp().clone(), Some(far));
            assert_eq!(mesh_all(t, world), vec![[0, 0, 0]]);
        };
        // Whether the queue is asked again before the job comes back or not.
        for asked in [false, true] {
            let job = job_out(&mut t, &world);
            if asked {
                let near = t.next_job(&world.scene, CAMERA).unwrap();
                assert_eq!(near.neighbourhood.section(), [0, 0, 0]);
                t.install(near.neighbourhood.stamp().clone(), Some([0, 0, 0]));
                t.mark([0, 0, 0], dirty::LIGHT);
            }
            t.keep(job.neighbourhood.stamp().clone());
            let own = own_first(&mut t, &world);
            finish(&mut t, &world, own);

            let job = job_out(&mut t, &world);
            if asked {
                let near = t.next_job(&world.scene, CAMERA).unwrap();
                assert_eq!(near.neighbourhood.section(), [0, 0, 0]);
                t.install(near.neighbourhood.stamp().clone(), Some([0, 0, 0]));
                t.mark([0, 0, 0], dirty::LIGHT);
            }
            t.give_up(job.neighbourhood.section());
            let own = own_first(&mut t, &world);
            // Its own job comes to nothing as well: it is still the player's change.
            t.give_up(own.neighbourhood.section());
            let own = own_first(&mut t, &world);
            finish(&mut t, &world, own);
        }
        assert!(t.next_job(&world.scene, CAMERA).is_none());
        assert_eq!(t.counts().2, 0);
    }

    #[test]
    fn changes_seen_from_one_place_do_not_pile_up() {
        let mut world = World::new(&surrounded());
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::new();
        let mut removed = Vec::new();
        t.sync(&world.scene, &mut removed);
        mesh_all(&mut t, &world);
        for i in 0..200 {
            world.set(3, 3, 3, if i % 2 == 0 { testing::stone() } else { 0 });
            world.publish();
            t.sync(&world.scene, &mut removed);
            assert!(mesh_all(&mut t, &world).contains(&[0, 0, 0]));
        }
        assert!(t.dirty_keys.len() <= t.sections.len());
        // What changed is still found from another section, with a job out or not.
        t.mark([0, 0, 0], dirty::BLOCKS);
        let out = t.next_job(&world.scene, CAMERA).unwrap();
        t.mark([0, 0, 0], dirty::BLOCKS);
        t.mark([0, 1, 0], dirty::BLOCKS);
        let next = t.next_job(&world.scene, [0, 2, 0]).unwrap();
        assert_eq!(next.neighbourhood.section(), [0, 1, 0]);
        t.keep(next.neighbourhood.stamp().clone());
        t.keep(out.neighbourhood.stamp().clone());
        assert_eq!(mesh_all(&mut t, &world), vec![[0, 0, 0]]);
        // Nothing is left of it once the camera has moved on.
        assert!(t.next_job(&world.scene, [0, 1, 0]).is_none());
        assert!(t.dirty_keys.is_empty());
        t.mark([0, 0, 0], dirty::BLOCKS);
        assert_eq!(t.dirty_keys, vec![[0, 0, 0]]);
    }

    #[test]
    fn a_rescan_tells_the_graph_of_each_chunk_once() {
        let mut world = World::new(&surrounded());
        world.set(3, 3, 3, testing::stone());
        world.publish();
        let mut c = Culled::new([0, 1, 0]);
        // A level begins with a rescan, and with keys for the chunks loaded since.
        c.t.sync(&world.scene, &mut c.removed);
        assert_eq!(c.t.stats().rescans, 1);
        let chunks = |events: &[Event]| {
            let told = events.iter().filter(|e| matches!(e, Event::Chunk { .. }));
            told.count()
        };
        assert_eq!(chunks(&c.t.events), 9);
        c.tell();
        assert_eq!(c.mesh_all(&world), vec![[0, 0, 0]]);
        // With one asked for as chunks come and go: what left is gone, and the player's
        // own change goes first.
        world.load(1, 0);
        world.level.forget_chunk(1, 1);
        world.level.replace_block(5, 5, 5, testing::stone());
        world.publish();
        c.t.rescan_next();
        c.t.sync(&world.scene, &mut c.removed);
        assert_eq!(chunks(&c.t.events), 8);
        assert_eq!(c.t.counts().0, 8 * 4);
        c.tell();
        let own = c.t.next_job(&world.scene, c.camera).unwrap();
        assert_eq!((own.neighbourhood.section(), own.urgent), ([0, 0, 0], true));
    }

    #[test]
    fn what_the_graph_said_of_a_chunk_that_left_is_not_taken_for_its_successor() {
        let mut world = World::new(&surrounded());
        world.set(3, 3, 3, testing::stone());
        let mut c = Culled::new([0, 1, 0]);
        c.sync(&mut world);
        // Under the section that has yet to be meshed, nothing is reached.
        assert_eq!(c.t.reached(), 35);
        assert_eq!(c.mesh_all(&world), vec![[0, 0, 0]]);
        assert_eq!(c.t.reached(), 36);
        // The chunk leaves and comes back between two answers.
        world.level.forget_chunk(0, 0);
        world.publish();
        c.t.sync(&world.scene, &mut c.removed);
        world.load(0, 0);
        world.set(3, 3, 3, testing::stone());
        world.publish();
        c.t.sync(&world.scene, &mut c.removed);
        assert_eq!(c.t.reached(), 32);
        // An answer from before the graph heard of either is of the chunk that left.
        c.t.reach(&Delta {
            seq: c.seq,
            added: vec![[0, 0, 0]],
            ..Delta::default()
        });
        assert_eq!(c.t.reached(), 32);
        // The graph's own answer puts the new one in its place: where the walk had been
        // before the chunk left, it still is.
        c.tell();
        assert_eq!(c.t.reached(), 36);
        assert_eq!(c.mesh_all(&world), vec![[0, 0, 0]]);
        assert_eq!(c.t.reached(), 36);
    }

    #[test]
    fn another_level_starts_the_graph_again() {
        let (mut world, roof, _) = roofed();
        let mut c = Culled::new([0, 1, 0]);
        c.sync(&mut world);
        c.mesh_all(&world);
        world
            .publisher
            .begin_level(ruthenium_sim::scene::Dims::of(&world.level));
        c.t.sync(&world.scene, &mut c.removed);
        assert_eq!((c.t.counts(), c.t.reached()), ((0, 0, 0), 0));
        assert_eq!(c.removed.len(), roof.len());
        // The level is published again as the new one: told from the start.
        let (mut world, roof, _) = roofed();
        let (publisher, scene) = Scene::new(4096);
        world.publisher = publisher;
        world.scene = scene;
        world.level.track_changes(4096);
        world
            .publisher
            .begin_level(ruthenium_sim::scene::Dims::of(&world.level));
        c.sync(&mut world);
        assert_eq!(c.mesh_all(&world), roof);
    }

    #[test]
    fn sections_dropped_from_reach_before_camera_section_change_are_meshed_when_reached_again() {
        // Reproduces a server-switch / teleport race where sections are queued in `heap`
        // (`in_queue = true`), visibility temporarily removes all reached dirty sections
        // (`dirty_count == 0`), the camera moves to a new section (`rebuild_heap` clears
        // `heap` early), and visibility then re-adds the sections at the new camera.
        let mut world = World::new(&surrounded());
        for y in [3, 19, 35] {
            world.set(3, y, 3, testing::stone());
        }
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::culled(testing::table());
        let mut removed = Vec::new();
        t.set_batch(1);
        t.sync(&world.scene, &mut removed);
        let keys = vec![[0, 0, 0], [0, 1, 0], [0, 2, 0]];
        t.reach(&Delta {
            seq: 1,
            added: keys.clone(),
            ..Delta::default()
        });
        assert_eq!(t.counts().2, 3);
        // Pop one job at camera [0, 0, 0]: `rebuild_heap` queues the other two with
        // `in_queue = true`.
        let first = t.next_job(&world.scene, [0, 0, 0]).expect("first job");
        assert_eq!(first.neighbourhood.section(), [0, 0, 0]);
        assert_eq!(t.counts().2, 2);
        // Visibility temporarily drops reach on the remaining dirty sections (e.g.
        // camera teleported into an unloaded column before chunks arrived).
        t.reach(&Delta {
            seq: 2,
            removed: vec![[0, 1, 0], [0, 2, 0]],
            ..Delta::default()
        });
        assert_eq!(t.counts().2, 0);
        // Camera is now in a new section: `next_job` invokes `rebuild_heap` while
        // `dirty_count == 0`.
        assert!(t.next_job(&world.scene, [-1, 4, -1]).is_none());
        // Visibility catches up and reaches the sections again.
        t.reach(&Delta {
            seq: 3,
            added: vec![[0, 1, 0], [0, 2, 0]],
            ..Delta::default()
        });
        assert_eq!(t.counts().2, 2);
        // Both sections must be dispatched even without moving to another 16-block section.
        let mut rest = Vec::new();
        while let Some(job) = t.next_job(&world.scene, [-1, 4, -1]) {
            rest.push(job.neighbourhood.section());
        }
        rest.sort_unstable();
        assert_eq!(rest, vec![[0, 1, 0], [0, 2, 0]]);
    }

    #[test]
    fn sync_reports_epoch_changes_and_rebuild_heap_clears_unreached_in_queue() {
        let mut world = World::new(&surrounded());
        for y in [3, 19, 35] {
            world.set(3, y, 3, testing::stone());
        }
        world.publish();
        let mut t: Tracker<SectionKey> = Tracker::culled(testing::table());
        let mut removed = Vec::new();
        t.set_batch(1);
        assert!(t.sync(&world.scene, &mut removed));
        assert!(!t.sync(&world.scene, &mut removed));
        t.reach(&Delta {
            seq: 1,
            added: vec![[0, 0, 0], [0, 1, 0], [0, 2, 0]],
            ..Delta::default()
        });
        // Queue all three via `rebuild_heap`, popping `[0, 0, 0]`.
        assert_eq!(
            t.next_job(&world.scene, [0, 0, 0])
                .expect("first")
                .neighbourhood
                .section(),
            [0, 0, 0]
        );
        // Drop only `[0, 1, 0]` from reach so `dirty_count` stays non-zero (`1`).
        t.reach(&Delta {
            seq: 2,
            removed: vec![[0, 1, 0]],
            ..Delta::default()
        });
        assert_eq!(t.counts().2, 1);
        // Camera crosses into another section: `rebuild_heap` runs with `dirty_count > 0`.
        assert_eq!(
            t.next_job(&world.scene, [0, 2, 0])
                .expect("second")
                .neighbourhood
                .section(),
            [0, 2, 0]
        );
        // Re-reaching `[0, 1, 0]` must enqueue it immediately without moving sections again.
        t.reach(&Delta {
            seq: 3,
            added: vec![[0, 1, 0]],
            ..Delta::default()
        });
        assert_eq!(
            t.next_job(&world.scene, [0, 2, 0])
                .expect("re-reached")
                .neighbourhood
                .section(),
            [0, 1, 0]
        );
        // A new level epoch reports `true` again.
        world
            .publisher
            .begin_level(ruthenium_sim::scene::Dims::of(&world.level));
        assert!(t.sync(&world.scene, &mut removed));
        assert!(!t.sync(&world.scene, &mut removed));
    }
}
