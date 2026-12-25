//! Development: a copy of a depth attachment as a frame's window pass left it, read back
//! as floats, for measuring what the depths hide (the occlusion probe).

use std::sync::Arc;

use ash::vk;

use crate::depth::{DEPTH_RANGE, DepthTarget};
use crate::encoder::DEPTH_STAGES;
use crate::frame::{FrameCtx, FrameLoop};
use crate::memory::{Buffer, MemoryUse};
use crate::{Error, Gpu};

/// A copy recorded into a frame, waiting for that frame to finish.
#[derive(Debug)]
pub struct DepthShot {
    gpu: Arc<Gpu>,
    buffer: Option<Buffer>,
    extent: vk::Extent2D,
    frame: u64,
}

impl DepthShot {
    /// Records a copy of `depth`. `None` if its format is not 32-bit float.
    ///
    /// # Safety
    /// `ctx.cmd` is recording, outside a render pass, after a pass that drew into
    /// `depth` and kept it, which left it in `DEPTH_STENCIL_ATTACHMENT_OPTIMAL`; `depth`
    /// was made to be read back.
    pub(crate) unsafe fn record(
        gpu: &Arc<Gpu>,
        ctx: &FrameCtx,
        depth: &DepthTarget,
    ) -> Result<Option<DepthShot>, Error> {
        if depth.format() != vk::Format::D32_SFLOAT {
            return Ok(None);
        }
        let extent = depth.extent();
        let size = u64::from(extent.width) * u64::from(extent.height) * 4;
        let buffer = Buffer::new(
            gpu,
            size,
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryUse::Readback,
        )?;
        let to_copy = [vk::ImageMemoryBarrier2::default()
            .src_stage_mask(DEPTH_STAGES)
            .src_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::COPY)
            .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
            .old_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
            .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
            .image(depth.image().0)
            .subresource_range(DEPTH_RANGE)];
        // The next pass takes the image from UNDEFINED, so it is left as copied from. But
        // that pass waits for the stages that draw depths only, so those wait for the
        // copy; and the CPU reads what was copied.
        let after_copy = [
            vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_stage_mask(DEPTH_STAGES),
            vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COPY)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::HOST)
                .dst_access_mask(vk::AccessFlags2::HOST_READ),
        ];
        let region = vk::BufferImageCopy::default()
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::DEPTH,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            })
            .image_extent(vk::Extent3D {
                width: extent.width,
                height: extent.height,
                depth: 1,
            });
        // SAFETY: guaranteed by the caller; the buffer is fresh and large enough.
        unsafe {
            gpu.cmd_pipeline_barrier2(
                ctx.cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&to_copy),
            );
            gpu.device.cmd_copy_image_to_buffer(
                ctx.cmd,
                depth.image().0,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer.raw,
                &[region],
            );
            gpu.cmd_pipeline_barrier2(
                ctx.cmd,
                &vk::DependencyInfo::default().memory_barriers(&after_copy),
            );
        }
        Ok(Some(DepthShot {
            gpu: gpu.clone(),
            buffer: Some(buffer),
            extent,
            frame: ctx.number,
        }))
    }

    /// Whether the frame that copied it has finished.
    pub fn done(&self, frames: &FrameLoop) -> Result<bool, Error> {
        Ok(frames.completed()? >= self.frame)
    }

    /// The depths as `(width, height, rows top first)`: 1 at the near plane, 0 where
    /// nothing was drawn. Call once [`Self::done`].
    pub fn into_depths(mut self) -> (u32, u32, Vec<f32>) {
        let buffer = self.buffer.take().expect("live");
        let n = self.extent.width as usize * self.extent.height as usize;
        // SAFETY: the copy finished with its frame; Readback memory is host-visible and
        // coherent, nothing else writes it, and it holds n floats.
        let bytes = unsafe { std::slice::from_raw_parts(buffer.memory.mapped, n * 4) };
        let depths = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_ne_bytes(*b))
            .collect();
        // SAFETY: the GPU is done with it.
        unsafe { buffer.destroy(&self.gpu) };
        (self.extent.width, self.extent.height, depths)
    }
}

impl Drop for DepthShot {
    fn drop(&mut self) {
        if let Some(b) = self.buffer.take() {
            // Not read: wait for its frame before freeing it.
            // SAFETY: after the device is idle nothing uses the buffer.
            unsafe {
                let _ = self.gpu.device.device_wait_idle();
                b.destroy(&self.gpu);
            }
        }
    }
}
