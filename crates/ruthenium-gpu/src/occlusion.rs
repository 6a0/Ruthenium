//! Hiding terrain behind terrain on the GPU. A frame draws the sections it takes to be
//! seen, then the boxes of the sections it tests, against the depths so far and writing
//! neither colour nor depth: a fragment of a box that passes the depth test writes that
//! its section may be seen. The frame then draws triangles outside the picture whose
//! vertices write those answers into the draw commands of the sections not drawn yet,
//! which the pass draws next; before and after them the pass lets what was written settle
//! ([`crate::Pass::settle`]). What a pixel would show is never hidden: a
//! section is left out only when what was drawn is nearer than its whole box at every
//! pixel the box is on.
//!
//! The depths are never read by a shader, only tested against: reading them is slow
//! where the depth image is kept in a compressed form (several milliseconds a frame on
//! an integrated GPU), and the test is what such a GPU is quickest at. Nor is anything
//! done in a compute shader: going over to compute and back in the middle of a frame
//! stalls such a GPU for milliseconds, every few frames.
//!
//! The shaders are `ruthenium-shaders`' `cull_box.vert` and `cull_box.frag`, and
//! `cull_write.vert` and `cull_write.frag` (pipelines of the renderer's own, as they
//! draw into its pass); what they share is in `glsl/include/cull.glsl`. They read the frame's
//! data at set 1 and this module's set at set 2 of the shared pipeline layout: the
//! results (a word a section and frame in flight, which the CPU sets before the frame
//! and reads back when it has finished) and the frame's data again, as the words the
//! draw commands are made of.

use std::sync::Arc;

use ash::vk;

use crate::device::Gpu;
use crate::frame::MAX_FRAMES_IN_FLIGHT;
use crate::frame_data::FrameData;
use crate::memory::{Buffer, MemoryUse};
use crate::pipeline::InterfaceHash;
use crate::{Error, VkContext};

/// Descriptor set index of the steps' own set in the shared pipeline layout.
pub const CULL_SET: u32 = 2;
/// Bytes of the steps' push constants (`cull.glsl`'s block).
pub const CULL_PUSH_BYTES: usize = 28;
/// Vertices of one box (`cull_box.vert`): twelve triangles.
pub const CULL_BOX_VERTICES: u32 = 36;
/// Vertices that write one draw command's result (`cull_write.vert`): a triangle.
pub const CULL_WRITE_VERTICES: u32 = 3;

/// See the module docs.
pub struct Occlusion {
    gpu: Arc<Gpu>,
    layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    results: Option<Buffer>,
    /// How many sections one frame can have results for.
    capacity: u32,
}

impl std::fmt::Debug for Occlusion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Occlusion")
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}

/// The set's part of the pipelines' interface, for the pipeline cache's name.
pub(crate) fn hash_interface(h: &mut InterfaceHash) {
    h.u32(CULL_SET);
    for (binding, stages) in BINDINGS.iter().enumerate() {
        h.u32(binding as u32).u32(stages.as_raw());
    }
}

/// The set's bindings, by number, both storage buffers: the results, which the boxes'
/// fragments write and `cull_write.vert`'s vertices read, and the frame's data, which
/// those vertices write.
const BINDINGS: [vk::ShaderStageFlags; 2] = [
    vk::ShaderStageFlags::from_raw(
        vk::ShaderStageFlags::FRAGMENT.as_raw() | vk::ShaderStageFlags::VERTEX.as_raw(),
    ),
    vk::ShaderStageFlags::VERTEX,
];

impl Occlusion {
    /// The set, its results for `capacity` sections a frame, and `frame_data`'s buffer
    /// as the words draw commands are written into.
    pub fn new(gpu: Arc<Gpu>, frame_data: &FrameData, capacity: u32) -> Result<Occlusion, Error> {
        let capacity = capacity.max(1);
        let mut o = Occlusion {
            layout: vk::DescriptorSetLayout::null(),
            pool: vk::DescriptorPool::null(),
            set: vk::DescriptorSet::null(),
            results: None,
            capacity,
            gpu,
        };
        // Drop destroys whatever was created if a step fails.
        let d = &o.gpu.device;
        let bindings: Vec<_> = BINDINGS
            .iter()
            .enumerate()
            .map(|(i, stages)| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(i as u32)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(*stages)
            })
            .collect();
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        // SAFETY: plain object creation; destroyed in Drop.
        o.layout = unsafe { d.create_descriptor_set_layout(&info, None) }
            .ctx("vkCreateDescriptorSetLayout(occlusion)")?;
        let sizes = [vk::DescriptorPoolSize {
            ty: vk::DescriptorType::STORAGE_BUFFER,
            descriptor_count: BINDINGS.len() as u32,
        }];
        let info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(&sizes);
        // SAFETY: as above.
        o.pool = unsafe { d.create_descriptor_pool(&info, None) }
            .ctx("vkCreateDescriptorPool(occlusion)")?;
        let layouts = [o.layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(o.pool)
            .set_layouts(&layouts);
        // SAFETY: the pool has room for exactly this set; it is freed with the pool.
        o.set = unsafe { d.allocate_descriptor_sets(&info) }
            .ctx("vkAllocateDescriptorSets(occlusion)")?[0];
        let results = Buffer::new(
            &o.gpu,
            u64::from(capacity) * 4 * MAX_FRAMES_IN_FLIGHT as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryUse::Readback,
        )?;
        assert!(
            !results.memory.mapped.is_null(),
            "read-back memory is host-visible"
        );
        let buffers = [
            [vk::DescriptorBufferInfo::default()
                .buffer(results.raw)
                .offset(0)
                .range(vk::WHOLE_SIZE)],
            [vk::DescriptorBufferInfo::default()
                .buffer(frame_data.buffer())
                .offset(0)
                .range(vk::WHOLE_SIZE)],
        ];
        o.results = Some(results);
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(o.set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&buffers[0]),
            vk::WriteDescriptorSet::default()
                .dst_set(o.set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&buffers[1]),
        ];
        // SAFETY: the set is not in use; the buffers are alive (the frame's data
        // outlives this value: its owner drops this first).
        unsafe { o.gpu.device.update_descriptor_sets(&writes, &[]) };
        Ok(o)
    }

    /// The layout of set 2, for the shared pipeline layout.
    pub fn layout(&self) -> vk::DescriptorSetLayout {
        self.layout
    }

    /// Whether a frame can use this: the GPU lets a fragment shader and a vertex
    /// shader write into a buffer.
    pub fn usable(&self) -> bool {
        let optional = &self.gpu.caps().optional;
        optional.fragment_stores_and_atomics && optional.vertex_pipeline_stores_and_atomics
    }

    /// How many sections a frame can have results for.
    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    /// The word of the results that is the first of frame slot `slot`'s, for the push
    /// constants.
    pub fn results_word(&self, slot: usize) -> u32 {
        assert!(slot < MAX_FRAMES_IN_FLIGHT, "frame slot {slot}");
        slot as u32 * self.capacity
    }

    /// Sets the first results of frame slot `slot` to `words`, a word a section: what
    /// a section's result is unless a fragment of its box writes it (0 for one whose
    /// box the frame draws, anything else for one it takes to be seen).
    ///
    /// # Safety
    /// The frame that last used `slot` has finished (as it has once `FrameLoop::begin`
    /// has given out the slot again), and its results have been read if they are
    /// wanted.
    ///
    /// # Panics
    /// If there are more words than [`Self::capacity`].
    pub unsafe fn set_results(&self, slot: usize, words: &[u32]) {
        assert!(
            words.len() <= self.capacity as usize,
            "{} results",
            words.len()
        );
        let first = self.results_word(slot) as usize;
        let results = self.results.as_ref().expect("live");
        // SAFETY: the range is inside the mapping; the caller guarantees nothing on the
        // GPU reads or writes it; mappings are aligned for words.
        unsafe {
            std::ptr::copy_nonoverlapping(
                words.as_ptr(),
                results.memory.mapped.cast::<u32>().add(first),
                words.len(),
            );
        }
    }

    /// Copies the first `count` results of frame slot `slot` into `out` (emptied first):
    /// a word a section, 0 for hidden.
    ///
    /// # Safety
    /// The frame that last used `slot` has finished (as it has once `FrameLoop::begin`
    /// has given out the slot again), and had at least `count` results set.
    pub unsafe fn read_results(&self, slot: usize, count: u32, out: &mut Vec<u32>) {
        let count = count.min(self.capacity) as usize;
        let first = self.results_word(slot) as usize;
        out.clear();
        out.reserve(count);
        let results = self.results.as_ref().expect("live");
        // SAFETY: the range is inside the mapping (count is at most a slot's share);
        // the caller guarantees the GPU has finished writing it; the memory is
        // host-coherent, and mappings are aligned for words.
        unsafe {
            let words = results.memory.mapped.cast::<u32>().add(first);
            out.extend_from_slice(std::slice::from_raw_parts(words, count));
        }
    }

    /// Binds the set for a frame's draws: the boxes' fragments write the results
    /// through it, and `cull_write.vert`'s vertices the draw commands.
    ///
    /// # Safety
    /// `cmd` is recording a frame; `layout` is the layout made with [`Self::layout`] as
    /// set 2.
    pub(crate) unsafe fn bind(&self, cmd: vk::CommandBuffer, layout: vk::PipelineLayout) {
        // SAFETY: the caller's.
        unsafe {
            self.gpu.device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                layout,
                CULL_SET,
                &[self.set],
                &[],
            );
        }
    }
}

impl Drop for Occlusion {
    fn drop(&mut self) {
        let gpu = &self.gpu;
        let d = &gpu.device;
        // SAFETY: the owner drops it once the GPU is idle (after the frame loop).
        unsafe {
            if let Some(b) = self.results.take() {
                b.destroy(gpu);
            }
            if self.pool != vk::DescriptorPool::null() {
                d.destroy_descriptor_pool(self.pool, None);
            }
            if self.layout != vk::DescriptorSetLayout::null() {
                d.destroy_descriptor_set_layout(self.layout, None);
            }
        }
    }
}
