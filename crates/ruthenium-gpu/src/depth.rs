//! A depth attachment: one image the size of the colour target it is used with, cleared
//! at the start of each pass and never kept after it.
//!
//! Depth is reversed: the near plane is 1 and the far distance 0, so a pass clears to 0
//! and nearer fragments have greater values. With a float format this spreads precision
//! evenly over distance.

use std::sync::Arc;

use ash::vk;

use crate::memory::Image;
use crate::{Error, Gpu};

/// The depth every pass clears to: the far distance.
pub const DEPTH_CLEAR: f32 = 0.0;

/// The depth aspect of a depth image's one level.
pub(crate) const DEPTH_RANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::DEPTH,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

/// See the module docs.
#[derive(Debug)]
pub struct DepthTarget {
    gpu: Arc<Gpu>,
    image: Option<Image>,
    format: vk::Format,
    extent: vk::Extent2D,
    read_back: bool,
    transient: bool,
    lazily_allocated: bool,
}

impl DepthTarget {
    /// A depth image of `extent` in the device's depth format ([`Gpu::depth_format`]).
    /// With `read_back` its depths can be copied out (development: the occlusion
    /// probe); not otherwise, as a driver may keep such an image in a slower form.
    pub fn new(gpu: Arc<Gpu>, extent: vk::Extent2D, read_back: bool) -> Result<DepthTarget, Error> {
        let format = gpu.depth_format();
        let mut usage = vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;
        if read_back {
            usage |= vk::ImageUsageFlags::TRANSFER_SRC;
        }
        let image = Image::new_2d(&gpu, format, extent, 1, usage)?;
        Ok(DepthTarget {
            gpu,
            image: Some(image),
            format,
            extent,
            read_back,
            transient: false,
            lazily_allocated: false,
        })
    }

    /// A transient depth image (`TRANSIENT_ATTACHMENT`, backed by `LAZILY_ALLOCATED` tile
    /// memory when the adapter supports it) for single-pass rendering where depths are
    /// cleared on load and discarded on store (`keep_depth == false`).
    pub fn new_transient(gpu: Arc<Gpu>, extent: vk::Extent2D) -> Result<DepthTarget, Error> {
        let format = gpu.depth_format();
        let (image, lazily_allocated) = Image::new_2d_transient(
            &gpu,
            format,
            extent,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
        )?;
        Ok(DepthTarget {
            gpu,
            image: Some(image),
            format,
            extent,
            read_back: false,
            transient: true,
            lazily_allocated,
        })
    }

    pub fn format(&self) -> vk::Format {
        self.format
    }

    pub fn extent(&self) -> vk::Extent2D {
        self.extent
    }

    /// Whether the depths can be copied out.
    pub fn read_back(&self) -> bool {
        self.read_back
    }

    /// Whether the image was created with `TRANSIENT_ATTACHMENT` (must never use `keep_depth`).
    pub fn transient(&self) -> bool {
        self.transient
    }

    /// Whether the image is backed by `LAZILY_ALLOCATED` tile memory.
    pub fn lazily_allocated(&self) -> bool {
        self.lazily_allocated
    }

    /// Bytes of the image, as the format stores a texel.
    pub fn bytes(&self) -> u64 {
        u64::from(self.extent.width) * u64::from(self.extent.height) * 4
    }

    pub(crate) fn image(&self) -> (vk::Image, vk::ImageView) {
        let i = self.image.as_ref().expect("live");
        (i.raw, i.view)
    }

    /// Destroys the depth image immediately without calling `vkDeviceWaitIdle`.
    ///
    /// # Safety
    /// Every command buffer that referenced this depth image must have completed execution.
    pub unsafe fn destroy_now(mut self) {
        if let Some(i) = self.image.take() {
            // SAFETY: caller guarantees no in-flight GPU work references this image.
            unsafe { i.destroy(&self.gpu) };
        }
    }
}

impl Drop for DepthTarget {
    fn drop(&mut self) {
        let Some(i) = self.image.take() else {
            return;
        };
        // Safety-net path when dropped directly without timeline retirement: wait idle.
        // SAFETY: after the device is idle nothing uses the image.
        unsafe {
            let _ = self.gpu.device.device_wait_idle();
            i.destroy(&self.gpu);
        }
    }
}
