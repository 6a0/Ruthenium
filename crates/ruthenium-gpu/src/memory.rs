//! Device memory: a memory type chosen for each use, and one dedicated allocation per
//! buffer or image.
//!
//! Ruthenium creates few, large GPU objects (the upload ring, atlases, later the terrain
//! arenas) and sub-allocates inside them itself, so a general-purpose allocator buys little.
//! This module is the seam where one would go (gpu-allocator 0.28 does not build against
//! the pinned ash, which dropped `push_next`).

use std::sync::atomic::Ordering;

use ash::vk;
use ash::vk::TaggedStructure;

use crate::device::Gpu;
use crate::{Error, VkContext};

/// What a buffer or image is for, which decides its memory type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemoryUse {
    /// Only the GPU touches it; filled by copies (textures, meshes).
    GpuOnly,
    /// Written once, sequentially, by the CPU and read by a GPU copy (staging). Kept out of
    /// device-local host-visible memory, which on discrete GPUs without resizable BAR is a
    /// 256 MiB window better left to per-frame data.
    Upload,
    /// Written by GPU copies and read by the CPU (readback, checks).
    Readback,
    /// Written by the CPU every frame, sequentially, and read by shaders: device-local
    /// host-visible memory (the BAR window on discrete GPUs) if there is any.
    Dynamic,
}

impl MemoryUse {
    /// How many uses there are, and this one's place among them (for the byte counts).
    pub(crate) const COUNT: usize = 4;

    fn index(self) -> usize {
        match self {
            MemoryUse::GpuOnly => 0,
            MemoryUse::Upload => 1,
            MemoryUse::Readback => 2,
            MemoryUse::Dynamic => 3,
        }
    }

    /// Flags a type must have, flags it should have, and flags it should not have.
    fn flags(
        self,
    ) -> (
        vk::MemoryPropertyFlags,
        vk::MemoryPropertyFlags,
        vk::MemoryPropertyFlags,
    ) {
        type F = vk::MemoryPropertyFlags;
        match self {
            MemoryUse::GpuOnly => (F::empty(), F::DEVICE_LOCAL, F::HOST_VISIBLE),
            MemoryUse::Upload => (
                F::HOST_VISIBLE | F::HOST_COHERENT,
                F::empty(),
                F::DEVICE_LOCAL | F::HOST_CACHED,
            ),
            MemoryUse::Readback => (
                F::HOST_VISIBLE | F::HOST_COHERENT,
                F::HOST_CACHED,
                F::DEVICE_LOCAL,
            ),
            MemoryUse::Dynamic => (
                F::HOST_VISIBLE | F::HOST_COHERENT,
                F::DEVICE_LOCAL,
                F::HOST_CACHED,
            ),
        }
    }
}

/// Memory types Ruthenium never allocates from: they need features it does not enable.
const NEVER: vk::MemoryPropertyFlags = vk::MemoryPropertyFlags::from_raw(
    vk::MemoryPropertyFlags::PROTECTED.as_raw()
        | vk::MemoryPropertyFlags::LAZILY_ALLOCATED.as_raw()
        | vk::MemoryPropertyFlags::DEVICE_COHERENT_AMD.as_raw()
        | vk::MemoryPropertyFlags::DEVICE_UNCACHED_AMD.as_raw(),
);

/// The memory types in `type_bits` that suit `usage`, best first: types with every
/// preferred flag before others, then fewer unwanted flags, then the driver's order.
/// Returns the indices and how many there are.
pub(crate) fn ranked_types(
    props: &vk::PhysicalDeviceMemoryProperties,
    type_bits: u32,
    usage: MemoryUse,
) -> ([u32; vk::MAX_MEMORY_TYPES], usize) {
    let (required, preferred, unwanted) = usage.flags();
    let mut out = [0u32; vk::MAX_MEMORY_TYPES];
    let mut n = 0;
    for (i, t) in props.memory_types_as_slice().iter().enumerate() {
        let f = t.property_flags;
        if type_bits & (1 << i) != 0 && f.contains(required) && !f.intersects(NEVER) {
            out[n] = i as u32;
            n += 1;
        }
    }
    let types = props.memory_types_as_slice();
    out[..n].sort_by_key(|&i| {
        let f = types[i as usize].property_flags;
        (
            !f.contains(preferred),
            (f & unwanted).as_raw().count_ones(),
            i,
        )
    });
    (out, n)
}

/// One `VkDeviceMemory`, mapped for its whole size if it is host-visible, or a
/// sub-allocated slice inside a shared small-image slab (`slab: Some(slab_id)`).
#[derive(Debug)]
pub(crate) struct Allocation {
    pub memory: vk::DeviceMemory,
    /// Byte offset inside `memory` (`0` for dedicated allocations).
    pub offset: u64,
    /// Start of the mapping, or null.
    pub mapped: *mut u8,
    /// Its size and use, counted in [`Gpu::memory_report`].
    size: u64,
    usage: MemoryUse,
    /// Slab index inside [`ImageSlabPool`], or `None` for a dedicated `vkAllocateMemory`.
    slab: Option<u32>,
}

#[cfg(test)]
impl Allocation {
    /// Of no memory, for tests without a device.
    pub(crate) fn unbacked() -> Allocation {
        Allocation {
            memory: vk::DeviceMemory::null(),
            offset: 0,
            mapped: std::ptr::null_mut(),
            size: 0,
            usage: MemoryUse::GpuOnly,
            slab: None,
        }
    }
}

/// Shared 2 MiB device-local slabs for small sampled images (`<= 1 MiB`), reducing
/// `vkAllocateMemory` count and per-allocation driver alignment padding (including Intel
/// ANV's CCS_E aux metadata and NVIDIA's 64/128 KiB block-linear alignment on 256×256 and
/// 512×256 mipmapped textures) without affecting large atlases or render targets.
const SLAB_BYTES: u64 = 2 << 20;
const SLAB_MAX_IMAGE: u64 = 1 << 20;
const SLAB_MAX_ALIGN: u64 = 128 << 10;

#[derive(Debug)]
struct ImageSlab {
    memory: vk::DeviceMemory,
    memory_type: u32,
    size: u64,
    live: u32,
    /// Disjoint free intervals `(offset, length)`, sorted by `offset`.
    free: Vec<(u64, u64)>,
}

impl ImageSlab {
    fn new(memory: vk::DeviceMemory, memory_type: u32, size: u64) -> ImageSlab {
        ImageSlab {
            memory,
            memory_type,
            size,
            live: 0,
            free: vec![(0, size)],
        }
    }

    fn alloc(&mut self, size: u64, align: u64) -> Option<u64> {
        let align = align.max(1);
        for i in 0..self.free.len() {
            let (start, len) = self.free[i];
            let aligned = start.next_multiple_of(align);
            let pad = aligned.checked_sub(start)?;
            if pad + size <= len {
                let end = start + len;
                let after = aligned + size;
                if pad == 0 && after == end {
                    self.free.remove(i);
                } else if pad == 0 {
                    self.free[i] = (after, end - after);
                } else if after == end {
                    self.free[i] = (start, pad);
                } else {
                    self.free[i] = (start, pad);
                    self.free.insert(i + 1, (after, end - after));
                }
                self.live += 1;
                return Some(aligned);
            }
        }
        None
    }

    fn free_range(&mut self, offset: u64, size: u64) {
        self.live -= 1;
        let idx = self.free.partition_point(|&(start, _)| start < offset);
        self.free.insert(idx, (offset, size));
        // Coalesce with next interval.
        if idx + 1 < self.free.len() && self.free[idx].0 + self.free[idx].1 == self.free[idx + 1].0
        {
            let next_len = self.free.remove(idx + 1).1;
            self.free[idx].1 += next_len;
        }
        // Coalesce with previous interval.
        if idx > 0 && self.free[idx - 1].0 + self.free[idx - 1].1 == self.free[idx].0 {
            let cur_len = self.free.remove(idx).1;
            self.free[idx - 1].1 += cur_len;
        }
    }
}

/// Pool of shared device-local slabs for small sampled `VkImage`s.
#[derive(Debug, Default)]
pub(crate) struct ImageSlabPool {
    slabs: Vec<Option<ImageSlab>>,
}

impl ImageSlabPool {
    fn try_alloc(
        &mut self,
        type_bits: u32,
        size: u64,
        align: u64,
    ) -> Option<(u32, vk::DeviceMemory, u64)> {
        for (i, slot) in self.slabs.iter_mut().enumerate() {
            let Some(slab) = slot.as_mut() else {
                continue;
            };
            if (type_bits & (1u32 << slab.memory_type)) == 0 {
                continue;
            }
            if let Some(offset) = slab.alloc(size, align) {
                return Some((i as u32, slab.memory, offset));
            }
        }
        None
    }

    fn insert(&mut self, slab: ImageSlab) -> u32 {
        if let Some(pos) = self.slabs.iter().position(Option::is_none) {
            self.slabs[pos] = Some(slab);
            pos as u32
        } else {
            let id = self.slabs.len() as u32;
            self.slabs.push(Some(slab));
            id
        }
    }

    /// Returns the slab's `(memory, size)` when its last live image is freed so empty slabs
    /// return their memory immediately.
    fn free(&mut self, slab_id: u32, offset: u64, size: u64) -> Option<(vk::DeviceMemory, u64)> {
        let slab = self.slabs[slab_id as usize].as_mut().expect("live slab");
        slab.free_range(offset, size);
        if slab.live > 0 {
            return None;
        }
        let s = self.slabs[slab_id as usize].take().expect("checked");
        Some((s.memory, s.size))
    }

    pub(crate) fn drain_all(&mut self) -> Vec<(vk::DeviceMemory, u64)> {
        let mut out = Vec::new();
        for slot in &mut self.slabs {
            if let Some(s) = slot.take() {
                debug_assert_eq!(s.live, 0, "image slab still had {} live images", s.live);
                out.push((s.memory, s.size));
            }
        }
        out
    }
}

/// One memory heap of the device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapReport {
    pub size: u64,
    /// The heap is the GPU's own memory (on an integrated GPU: every heap).
    pub device_local: bool,
    /// What this process uses of the heap and may use in all, as the driver estimates
    /// them (`VK_EXT_memory_budget`); `None` without the extension.
    pub usage: Option<u64>,
    pub budget: Option<u64>,
}

/// The device memory Ruthenium has allocated, in bytes by use, beside what the driver
/// reports for each heap. Swapchain images are the driver's and are not counted here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryReport {
    /// Live `vkAllocateMemory` allocations.
    pub allocations: u32,
    /// Textures and render targets (later: meshes).
    pub gpu_only: u64,
    /// The staging ring.
    pub upload: u64,
    pub readback: u64,
    /// Per-frame data the CPU writes and shaders read.
    pub dynamic: u64,
    /// Small sampled images (`<= 1 MiB`) that bypassed `ImageSlabPool` into dedicated allocs.
    pub slab_overflow_images: u64,
    pub heaps: Vec<HeapReport>,
}

impl MemoryReport {
    /// Every byte allocated, whatever its use.
    pub fn allocated(&self) -> u64 {
        self.gpu_only + self.upload + self.readback + self.dynamic
    }
}

/// The object an allocation is dedicated to (`VkMemoryDedicatedAllocateInfo`).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Dedicated {
    Buffer(vk::Buffer),
    Image(vk::Image),
}

impl Gpu {
    /// Allocates memory for one object, trying the suitable memory types best first (a
    /// full heap falls through to the next type).
    pub(crate) fn allocate(
        &self,
        req: &vk::MemoryRequirements,
        usage: MemoryUse,
        dedicated: Dedicated,
    ) -> Result<Allocation, Error> {
        let limit = self.caps().max_memory_allocations;
        if self.allocations.fetch_add(1, Ordering::Relaxed) >= limit {
            self.allocations.fetch_sub(1, Ordering::Relaxed);
            return Err(Error::Vk {
                call: "vkAllocateMemory (maxMemoryAllocationCount reached)",
                result: vk::Result::ERROR_TOO_MANY_OBJECTS,
            });
        }
        let result = self.allocate_counted(req, usage, dedicated);
        match &result {
            Ok(a) => {
                self.allocations_total.fetch_add(1, Ordering::Relaxed);
                self.allocated[a.usage.index()].fetch_add(a.size, Ordering::Relaxed);
            }
            Err(_) => {
                self.allocations.fetch_sub(1, Ordering::Relaxed);
            }
        }
        result
    }

    /// Every byte allocated now, whatever its use, without asking the driver
    /// ([`MemoryReport::allocated`]).
    pub fn allocated_bytes(&self) -> u64 {
        (self.allocated.iter())
            .map(|a| a.load(Ordering::Relaxed))
            .sum()
    }

    /// Monotonic count of successful `vkAllocateMemory` calls on this device so far.
    pub fn total_allocations(&self) -> u64 {
        self.allocations_total.load(Ordering::Relaxed)
    }

    /// What is allocated now, and the heaps as the driver reports them now.
    pub fn memory_report(&self) -> MemoryReport {
        let bytes = |u: MemoryUse| self.allocated[u.index()].load(Ordering::Relaxed);
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let has_budget = self.caps().memory_budget;
        if has_budget {
            let mut props = vk::PhysicalDeviceMemoryProperties2::default().push(&mut budget);
            // SAFETY: plain query; the budget struct is chained only when the device has
            // (and enabled) VK_EXT_memory_budget.
            unsafe {
                self.instance
                    .raw
                    .get_physical_device_memory_properties2(self.physical, &mut props);
            }
        }
        let heaps = self
            .memory_properties
            .memory_heaps_as_slice()
            .iter()
            .enumerate()
            .map(|(i, h)| HeapReport {
                size: h.size,
                device_local: h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL),
                usage: has_budget.then(|| budget.heap_usage[i]),
                budget: has_budget.then(|| budget.heap_budget[i]),
            })
            .collect();
        MemoryReport {
            allocations: self.allocations.load(Ordering::Relaxed),
            gpu_only: bytes(MemoryUse::GpuOnly),
            upload: bytes(MemoryUse::Upload),
            readback: bytes(MemoryUse::Readback),
            dynamic: bytes(MemoryUse::Dynamic),
            slab_overflow_images: self.slab_overflow_images.load(Ordering::Relaxed),
            heaps,
        }
    }

    fn allocate_counted(
        &self,
        req: &vk::MemoryRequirements,
        usage: MemoryUse,
        dedicated: Dedicated,
    ) -> Result<Allocation, Error> {
        let (types, n) = ranked_types(&self.memory_properties, req.memory_type_bits, usage);
        let mut last = vk::Result::ERROR_OUT_OF_DEVICE_MEMORY;
        for &type_index in &types[..n] {
            let mut dedicated_info = match dedicated {
                Dedicated::Buffer(b) => vk::MemoryDedicatedAllocateInfo::default().buffer(b),
                Dedicated::Image(i) => vk::MemoryDedicatedAllocateInfo::default().image(i),
            };
            let info = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(type_index)
                .push(&mut dedicated_info);
            // SAFETY: valid allocate info; the dedicated object is live and unbound.
            let memory = match unsafe { self.device.allocate_memory(&info, None) } {
                Ok(m) => m,
                Err(
                    e @ (vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
                    | vk::Result::ERROR_OUT_OF_HOST_MEMORY),
                ) => {
                    last = e;
                    continue;
                }
                Err(e) => {
                    return Err(Error::Vk {
                        call: "vkAllocateMemory",
                        result: e,
                    });
                }
            };
            let flags = self.memory_properties.memory_types[type_index as usize].property_flags;
            let mapped = if usage != MemoryUse::GpuOnly
                && flags.contains(vk::MemoryPropertyFlags::HOST_VISIBLE)
            {
                // SAFETY: host-visible memory, mapped once for its whole size.
                match unsafe {
                    self.device
                        .map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
                } {
                    Ok(p) => p.cast::<u8>(),
                    Err(e) => {
                        // SAFETY: just allocated, unused.
                        unsafe { self.device.free_memory(memory, None) };
                        return Err(Error::Vk {
                            call: "vkMapMemory",
                            result: e,
                        });
                    }
                }
            } else {
                std::ptr::null_mut()
            };
            return Ok(Allocation {
                memory,
                offset: 0,
                mapped,
                size: req.size,
                usage,
                slab: None,
            });
        }
        Err(Error::Vk {
            call: "vkAllocateMemory",
            result: last,
        })
    }

    /// Allocates GPU-only memory for a transient attachment image, preferring
    /// `LAZILY_ALLOCATED` on-chip tile memory when the adapter advertises one, and falling
    /// back to standard `MemoryUse::GpuOnly` memory otherwise.
    pub(crate) fn allocate_transient_image(
        &self,
        req: &vk::MemoryRequirements,
        image: vk::Image,
    ) -> Result<(Allocation, bool), Error> {
        let limit = self.caps().max_memory_allocations;
        let forbidden = vk::MemoryPropertyFlags::PROTECTED
            | vk::MemoryPropertyFlags::DEVICE_COHERENT_AMD
            | vk::MemoryPropertyFlags::DEVICE_UNCACHED_AMD;
        let lazy_type = self
            .memory_properties
            .memory_types_as_slice()
            .iter()
            .enumerate()
            .filter(|&(i, t)| {
                req.memory_type_bits & (1 << i) != 0
                    && t.property_flags
                        .contains(vk::MemoryPropertyFlags::LAZILY_ALLOCATED)
                    && !t.property_flags.intersects(forbidden)
            })
            .min_by_key(|&(i, t)| {
                (
                    !t.property_flags
                        .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL),
                    i,
                )
            })
            .map(|(i, _)| i as u32);
        if let Some(type_index) = lazy_type {
            if self.allocations.fetch_add(1, Ordering::Relaxed) >= limit {
                self.allocations.fetch_sub(1, Ordering::Relaxed);
                return self
                    .allocate(req, MemoryUse::GpuOnly, Dedicated::Image(image))
                    .map(|a| (a, false));
            }
            let mut dedicated_info = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let info = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(type_index)
                .push(&mut dedicated_info);
            // SAFETY: valid allocate info; `image` is live and unbound.
            match unsafe { self.device.allocate_memory(&info, None) } {
                Ok(memory) => {
                    self.allocations_total.fetch_add(1, Ordering::Relaxed);
                    self.allocated[MemoryUse::GpuOnly.index()]
                        .fetch_add(req.size, Ordering::Relaxed);
                    return Ok((
                        Allocation {
                            memory,
                            offset: 0,
                            mapped: std::ptr::null_mut(),
                            size: req.size,
                            usage: MemoryUse::GpuOnly,
                            slab: None,
                        },
                        true,
                    ));
                }
                Err(_) => {
                    self.allocations.fetch_sub(1, Ordering::Relaxed);
                }
            }
        }
        self.allocate(req, MemoryUse::GpuOnly, Dedicated::Image(image))
            .map(|a| (a, false))
    }

    /// Allocates GPU-only memory for a small sampled image from a shared 2 MiB slab when
    /// it fits, falling back to a dedicated allocation for large images.
    pub(crate) fn allocate_sampled_image(
        &self,
        req: &vk::MemoryRequirements,
        image: vk::Image,
    ) -> Result<Allocation, Error> {
        if req.size == 0 || req.size > SLAB_MAX_IMAGE || req.alignment > SLAB_MAX_ALIGN {
            if req.size > 0 && req.size <= (1 << 20) {
                self.slab_overflow_images.fetch_add(1, Ordering::Relaxed);
            }
            return self.allocate(req, MemoryUse::GpuOnly, Dedicated::Image(image));
        }
        let align = req.alignment.max(1);
        {
            let mut pool = self
                .image_slabs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((slab_id, memory, offset)) =
                pool.try_alloc(req.memory_type_bits, req.size, align)
            {
                return Ok(Allocation {
                    memory,
                    offset,
                    mapped: std::ptr::null_mut(),
                    size: req.size,
                    usage: MemoryUse::GpuOnly,
                    slab: Some(slab_id),
                });
            }
        }
        // No existing slab has room: allocate a fresh 2 MiB slab on the preferred memory type.
        let limit = self.caps().max_memory_allocations;
        if self.allocations.fetch_add(1, Ordering::Relaxed) >= limit {
            self.allocations.fetch_sub(1, Ordering::Relaxed);
            return self.allocate(req, MemoryUse::GpuOnly, Dedicated::Image(image));
        }
        let (types, n) = ranked_types(
            &self.memory_properties,
            req.memory_type_bits,
            MemoryUse::GpuOnly,
        );
        let mut created = None;
        for &type_index in &types[..n] {
            let info = vk::MemoryAllocateInfo::default()
                .allocation_size(SLAB_BYTES)
                .memory_type_index(type_index);
            // SAFETY: valid plain allocation; freed when slab empties or Gpu drops.
            match unsafe { self.device.allocate_memory(&info, None) } {
                Ok(memory) => {
                    created = Some((memory, type_index));
                    break;
                }
                Err(
                    vk::Result::ERROR_OUT_OF_DEVICE_MEMORY | vk::Result::ERROR_OUT_OF_HOST_MEMORY,
                ) => {
                    continue;
                }
                Err(e) => {
                    self.allocations.fetch_sub(1, Ordering::Relaxed);
                    return Err(Error::Vk {
                        call: "vkAllocateMemory",
                        result: e,
                    });
                }
            }
        }
        let Some((memory, type_index)) = created else {
            self.allocations.fetch_sub(1, Ordering::Relaxed);
            return self.allocate(req, MemoryUse::GpuOnly, Dedicated::Image(image));
        };
        self.allocations_total.fetch_add(1, Ordering::Relaxed);
        self.allocated[MemoryUse::GpuOnly.index()].fetch_add(SLAB_BYTES, Ordering::Relaxed);
        let mut slab = ImageSlab::new(memory, type_index, SLAB_BYTES);
        let offset = slab
            .alloc(req.size, align)
            .expect("fresh 2 MiB slab fits <= 512 KiB image");
        let slab_id = self
            .image_slabs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(slab);
        Ok(Allocation {
            memory,
            offset,
            mapped: std::ptr::null_mut(),
            size: req.size,
            usage: MemoryUse::GpuOnly,
            slab: Some(slab_id),
        })
    }

    /// Frees any cached empty image slabs before destroying the logical device.
    ///
    /// # Safety
    /// Every image created from this device has already been destroyed.
    pub(crate) unsafe fn destroy_image_slabs(&self) {
        let drained = self
            .image_slabs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain_all();
        for (memory, size) in drained {
            // SAFETY: caller guarantees no live images remain.
            unsafe { self.device.free_memory(memory, None) };
            self.allocations.fetch_sub(1, Ordering::Relaxed);
            self.allocated[MemoryUse::GpuOnly.index()].fetch_sub(size, Ordering::Relaxed);
        }
    }

    /// # Safety
    /// The GPU no longer uses the memory, and the object bound to it is destroyed.
    pub(crate) unsafe fn free(&self, a: Allocation) {
        if let Some(slab_id) = a.slab {
            let released = self
                .image_slabs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .free(slab_id, a.offset, a.size);
            if let Some((memory, size)) = released {
                // SAFETY: slab has zero live images; GPU no longer uses any of them.
                unsafe { self.device.free_memory(memory, None) };
                self.allocations.fetch_sub(1, Ordering::Relaxed);
                self.allocated[MemoryUse::GpuOnly.index()].fetch_sub(size, Ordering::Relaxed);
            }
            return;
        }
        // SAFETY: guaranteed by the caller; freeing also unmaps.
        unsafe { self.device.free_memory(a.memory, None) };
        self.allocations.fetch_sub(1, Ordering::Relaxed);
        self.allocated[a.usage.index()].fetch_sub(a.size, Ordering::Relaxed);
    }
}

/// A buffer with its own memory.
#[derive(Debug)]
pub(crate) struct Buffer {
    pub raw: vk::Buffer,
    pub memory: Allocation,
}

impl Buffer {
    pub(crate) fn new(
        gpu: &Gpu,
        size: u64,
        usage: vk::BufferUsageFlags,
        memory: MemoryUse,
    ) -> Result<Buffer, Error> {
        let families = gpu.buffer_families();
        let info = vk::BufferCreateInfo::default().size(size).usage(usage);
        // Shared with the transfer queue, if there is one, without ownership transfers.
        let info = match &families {
            Some(f) => info
                .sharing_mode(vk::SharingMode::CONCURRENT)
                .queue_family_indices(f),
            None => info.sharing_mode(vk::SharingMode::EXCLUSIVE),
        };
        let d = &gpu.device;
        // SAFETY: plain object creation; destroyed below on error, or by destroy().
        let raw = unsafe { d.create_buffer(&info, None) }.ctx("vkCreateBuffer")?;
        // SAFETY: live buffer.
        let req = unsafe { d.get_buffer_memory_requirements(raw) };
        let bound = gpu
            .allocate(&req, memory, Dedicated::Buffer(raw))
            .and_then(|m| {
                // SAFETY: fresh memory of a type the buffer accepts, of its required size.
                match unsafe { d.bind_buffer_memory(raw, m.memory, 0) } {
                    Ok(()) => Ok(m),
                    Err(e) => {
                        // SAFETY: unused.
                        unsafe { gpu.free(m) };
                        Err(Error::Vk {
                            call: "vkBindBufferMemory",
                            result: e,
                        })
                    }
                }
            });
        match bound {
            Ok(memory) => Ok(Buffer { raw, memory }),
            Err(e) => {
                // SAFETY: unused.
                unsafe { d.destroy_buffer(raw, None) };
                Err(e)
            }
        }
    }

    /// # Safety
    /// The GPU no longer uses the buffer.
    pub(crate) unsafe fn destroy(self, gpu: &Gpu) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            gpu.device.destroy_buffer(self.raw, None);
            gpu.free(self.memory);
        }
    }
}

/// A 2D image with its own memory and a view of every mip level.
#[derive(Debug)]
pub(crate) struct Image {
    pub raw: vk::Image,
    pub view: vk::ImageView,
    pub memory: Allocation,
}

impl Image {
    /// A 2D image that copies write and shaders sample, in GPU-only memory (sub-allocated
    /// from shared 2 MiB slabs when small).
    pub(crate) fn new_sampled(
        gpu: &Gpu,
        format: vk::Format,
        extent: vk::Extent2D,
        mip_levels: u32,
    ) -> Result<Image, Error> {
        // TRANSFER_SRC for reading textures back (checks, atlas dumps).
        let usage = vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::TRANSFER_SRC;
        Image::new_2d_with(gpu, format, extent, mip_levels, usage, true, false).map(|(img, _)| img)
    }

    /// A 2D image with `usage`, in GPU-only memory, with a view of every mip level (of
    /// its depth, for a depth attachment).
    pub(crate) fn new_2d(
        gpu: &Gpu,
        format: vk::Format,
        extent: vk::Extent2D,
        mip_levels: u32,
        usage: vk::ImageUsageFlags,
    ) -> Result<Image, Error> {
        Image::new_2d_with(gpu, format, extent, mip_levels, usage, false, false).map(|(img, _)| img)
    }

    /// A transient 2D attachment image (`TRANSIENT_ATTACHMENT`), backed by
    /// `LAZILY_ALLOCATED` tile memory when supported (falling back to `GpuOnly`).
    pub(crate) fn new_2d_transient(
        gpu: &Gpu,
        format: vk::Format,
        extent: vk::Extent2D,
        usage: vk::ImageUsageFlags,
    ) -> Result<(Image, bool), Error> {
        Image::new_2d_with(
            gpu,
            format,
            extent,
            1,
            usage | vk::ImageUsageFlags::TRANSIENT_ATTACHMENT,
            false,
            true,
        )
    }

    fn new_2d_with(
        gpu: &Gpu,
        format: vk::Format,
        extent: vk::Extent2D,
        mip_levels: u32,
        usage: vk::ImageUsageFlags,
        suballoc: bool,
        transient: bool,
    ) -> Result<(Image, bool), Error> {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(extent.into())
            .mip_levels(mip_levels)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        let d = &gpu.device;
        // SAFETY: plain object creation; everything is destroyed below on error.
        let raw = unsafe { d.create_image(&info, None) }.ctx("vkCreateImage")?;
        // SAFETY: live image.
        let req = unsafe { d.get_image_memory_requirements(raw) };
        let alloc_result = if transient {
            gpu.allocate_transient_image(&req, raw)
        } else if suballoc {
            gpu.allocate_sampled_image(&req, raw).map(|a| (a, false))
        } else {
            gpu.allocate(&req, MemoryUse::GpuOnly, Dedicated::Image(raw))
                .map(|a| (a, false))
        };
        let (memory, lazy) = match alloc_result {
            Ok(m) => m,
            Err(e) => {
                // SAFETY: unused.
                unsafe { d.destroy_image(raw, None) };
                return Err(e);
            }
        };
        let aspect_mask = if usage.contains(vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT) {
            vk::ImageAspectFlags::DEPTH
        } else {
            vk::ImageAspectFlags::COLOR
        };
        let view_info = vk::ImageViewCreateInfo::default()
            .image(raw)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask,
                base_mip_level: 0,
                level_count: mip_levels,
                base_array_layer: 0,
                layer_count: 1,
            });
        // SAFETY: fresh memory of a type the image accepts; the view matches the image.
        let view = unsafe {
            d.bind_image_memory(raw, memory.memory, memory.offset)
                .ctx("vkBindImageMemory")
                .and_then(|()| {
                    d.create_image_view(&view_info, None)
                        .ctx("vkCreateImageView")
                })
        };
        match view {
            Ok(view) => Ok((Image { raw, view, memory }, lazy)),
            Err(e) => {
                // SAFETY: unused.
                unsafe {
                    d.destroy_image(raw, None);
                    gpu.free(memory);
                }
                Err(e)
            }
        }
    }

    /// # Safety
    /// The GPU no longer uses the image, and no descriptor that may be used refers to it.
    pub(crate) unsafe fn destroy(self, gpu: &Gpu) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            gpu.device.destroy_image_view(self.view, None);
            gpu.device.destroy_image(self.raw, None);
            gpu.free(self.memory);
        }
    }
}

/// Bytes per texel of the uncompressed colour formats Ruthenium uploads.
pub fn texel_bytes(format: vk::Format) -> Option<u32> {
    use vk::Format as F;
    Some(match format {
        F::R8_UNORM => 1,
        F::R8G8_UNORM => 2,
        F::R8G8B8A8_UNORM | F::R8G8B8A8_SRGB | F::B8G8R8A8_UNORM | F::B8G8R8A8_SRGB => 4,
        F::R16G16B16A16_SFLOAT => 8,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type F = vk::MemoryPropertyFlags;

    fn props(types: &[F]) -> vk::PhysicalDeviceMemoryProperties {
        let mut p = vk::PhysicalDeviceMemoryProperties {
            memory_type_count: types.len() as u32,
            memory_heap_count: 1,
            ..Default::default()
        };
        for (i, &f) in types.iter().enumerate() {
            p.memory_types[i] = vk::MemoryType {
                property_flags: f,
                heap_index: 0,
            };
        }
        p
    }

    fn ranked(p: &vk::PhysicalDeviceMemoryProperties, bits: u32, u: MemoryUse) -> Vec<u32> {
        let (t, n) = ranked_types(p, bits, u);
        t[..n].to_vec()
    }

    /// A discrete GPU without resizable BAR, in the order NVIDIA lists its types.
    fn discrete() -> vk::PhysicalDeviceMemoryProperties {
        props(&[
            F::empty(),
            F::DEVICE_LOCAL,
            F::HOST_VISIBLE | F::HOST_COHERENT,
            F::HOST_VISIBLE | F::HOST_COHERENT | F::HOST_CACHED,
            F::DEVICE_LOCAL | F::HOST_VISIBLE | F::HOST_COHERENT,
        ])
    }

    #[test]
    fn discrete_gpu_keeps_staging_out_of_the_bar() {
        let p = discrete();
        assert_eq!(ranked(&p, !0, MemoryUse::GpuOnly)[0], 1);
        assert_eq!(ranked(&p, !0, MemoryUse::Upload), vec![2, 3, 4]);
        assert_eq!(ranked(&p, !0, MemoryUse::Readback), vec![3, 2, 4]);
        assert_eq!(ranked(&p, !0, MemoryUse::Dynamic), vec![4, 2, 3]);
    }

    #[test]
    fn unified_memory_uses_what_there_is() {
        let p = props(&[
            F::DEVICE_LOCAL,
            F::DEVICE_LOCAL | F::HOST_VISIBLE | F::HOST_COHERENT,
            F::DEVICE_LOCAL | F::HOST_VISIBLE | F::HOST_COHERENT | F::HOST_CACHED,
        ]);
        assert_eq!(ranked(&p, !0, MemoryUse::GpuOnly), vec![0, 1, 2]);
        assert_eq!(ranked(&p, !0, MemoryUse::Upload), vec![1, 2]);
    }

    #[test]
    fn only_types_the_object_accepts() {
        let p = discrete();
        assert_eq!(ranked(&p, 0b10000, MemoryUse::Upload), vec![4]);
        assert!(ranked(&p, 0b00010, MemoryUse::Upload).is_empty());
        // Device-local is preferred, not required.
        assert_eq!(ranked(&p, 0b01100, MemoryUse::GpuOnly), vec![2, 3]);
    }

    #[test]
    fn special_types_are_never_used() {
        let p = props(&[
            F::DEVICE_LOCAL | F::PROTECTED,
            F::DEVICE_LOCAL | F::DEVICE_COHERENT_AMD,
            F::DEVICE_LOCAL,
        ]);
        assert_eq!(ranked(&p, !0, MemoryUse::GpuOnly), vec![2]);
    }

    #[test]
    fn image_slab_honours_alignment_and_coalesces_on_free() {
        let mut slab = ImageSlab::new(vk::DeviceMemory::null(), 1, 65536);
        let a = slab.alloc(4096, 4096).unwrap();
        assert_eq!(a, 0);
        let b = slab.alloc(1024, 256).unwrap();
        assert_eq!(b, 4096);
        let c = slab.alloc(4096, 4096).unwrap();
        assert_eq!(c, 8192);
        // Padding gap [5120..8192) is preserved and reusable.
        let d = slab.alloc(2048, 1024).unwrap();
        assert_eq!(d, 5120);
        slab.free_range(b, 1024);
        slab.free_range(d, 2048);
        slab.free_range(c, 4096);
        slab.free_range(a, 4096);
        assert_eq!(slab.live, 0);
        assert_eq!(slab.free, vec![(0, 65536)]);
    }
}
