use ash::vk;
use ash::vk::TaggedStructure;

use crate::device::Gpu;
use crate::instance::Instance;
use crate::{Error, VkContext};

/// The user-facing presentation choice; the frame limiter and governor sit on top of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentPolicy {
    /// FIFO: no tearing, paced by the display.
    VSync,
    /// IMMEDIATE (tearing), else MAILBOX, else FIFO: vanilla's no-vsync order.
    NoVSync,
}

impl PresentPolicy {
    pub(crate) fn preference(self) -> &'static [vk::PresentModeKHR] {
        match self {
            PresentPolicy::VSync => &[vk::PresentModeKHR::FIFO],
            PresentPolicy::NoVSync => &[
                vk::PresentModeKHR::IMMEDIATE,
                vk::PresentModeKHR::MAILBOX,
                vk::PresentModeKHR::FIFO,
            ],
        }
    }
}

/// Formats Ruthenium renders to, in order of preference. Like vanilla, rendering is in
/// UNORM with no sRGB conversion on write; colours are already display-encoded.
const FORMATS: [vk::Format; 2] = [vk::Format::B8G8R8A8_UNORM, vk::Format::R8G8B8A8_UNORM];

/// The surface format Ruthenium renders to, out of what the surface offers: at start-up
/// and for every swapchain after. Ruthenium's bytes are display-encoded and must reach the
/// display as they are, so a surface with none of [`FORMATS`] in the sRGB colour space is
/// one it cannot present to (an sRGB format would encode them a second time); the error
/// says what the surface offers instead.
pub(crate) fn choose_format(
    formats: &[vk::SurfaceFormatKHR],
) -> Result<vk::SurfaceFormatKHR, String> {
    let found = FORMATS.iter().find_map(|&f| {
        formats
            .iter()
            .find(|s| s.format == f && s.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR)
    });
    if let Some(f) = found {
        return Ok(*f);
    }
    if formats.is_empty() {
        return Err("no surface formats for this window".into());
    }
    let mut offered = String::new();
    for (i, f) in formats.iter().take(6).enumerate() {
        if i > 0 {
            offered.push_str(", ");
        }
        offered.push_str(&format!("{:?} in {:?}", f.format, f.color_space));
    }
    if formats.len() > 6 {
        offered.push_str(&format!(" and {} more", formats.len() - 6));
    }
    Err(format!(
        "this window's surface has no 8-bit UNORM format in the sRGB colour space (it offers {offered})"
    ))
}

/// What the surface offers; with `srgb_only`, only the sRGB formats among it
/// ([`crate::PretendSrgb`]).
pub(crate) fn offered_formats(
    instance: &Instance,
    physical: vk::PhysicalDevice,
    surface: vk::SurfaceKHR,
    srgb_only: bool,
) -> Result<Vec<vk::SurfaceFormatKHR>, Error> {
    // SAFETY: plain query on a live physical device and surface.
    let mut formats = unsafe {
        instance
            .surface_fn
            .get_physical_device_surface_formats(physical, surface)
    }
    .ctx("vkGetPhysicalDeviceSurfaceFormatsKHR")?;
    if srgb_only {
        formats.retain(|f| {
            matches!(
                f.format,
                vk::Format::B8G8R8A8_SRGB
                    | vk::Format::R8G8B8A8_SRGB
                    | vk::Format::A8B8G8R8_SRGB_PACK32
            )
        });
    }
    Ok(formats)
}

/// The colour format swapchains for this GPU's surface will have (pipelines are built for
/// it before any swapchain exists, e.g. when the window starts minimised).
pub(crate) fn surface_format(gpu: &Gpu) -> Result<vk::Format, Error> {
    let srgb_only = gpu.pretend_srgb == crate::PretendSrgb::Always;
    let formats = offered_formats(&gpu.instance, gpu.physical, gpu.surface, srgb_only)?;
    choose_format(&formats)
        .map(|f| f.format)
        .map_err(Error::Unsupported)
}

pub(crate) struct Swapchain {
    pub raw: vk::SwapchainKHR,
    /// Which of the window's swapchains this is, counted from 1.
    pub generation: u32,
    pub format: vk::Format,
    pub extent: vk::Extent2D,
    pub present_mode: vk::PresentModeKHR,
    /// Present modes this swapchain may switch to inline via `VkSwapchainPresentModeInfoKHR`
    /// without recreating the swapchain (`VK_KHR/EXT_swapchain_maintenance1`).
    pub compatible_modes: Vec<vk::PresentModeKHR>,
    /// The images can be copied from (development screenshots).
    pub readable: bool,
    pub images: Vec<vk::Image>,
    pub views: Vec<vk::ImageView>,
    /// One per image: signalled by the frame's submit, waited by its present. Indexed by
    /// image, because an image is only re-acquired once its previous present is done.
    pub render_done: Vec<vk::Semaphore>,
}

/// Default minimum swapchain image count for a present policy and look-ahead depth.
/// `FIFO` uses 3 images (paced by `present_wait`); `NoVSync` uses 3 images at
/// `frames_ahead == 0` and 4 images when `frames_ahead >= 1` so Wayland compositors
/// holding two images during compositing do not stall `vkAcquireNextImageKHR`.
pub(crate) fn default_image_count(policy: PresentPolicy, frames_ahead: u64) -> u32 {
    if policy == PresentPolicy::NoVSync && frames_ahead >= 1 {
        4
    } else {
        3
    }
}

/// Computes the swapchain image usage flags: minimal (`COLOR_ATTACHMENT`) by default so
/// Wayland/PRIME drivers can choose compressed/direct-scanout modifiers, adding
/// `TRANSFER_SRC` only when screenshots or readbacks are requested and supported.
pub(crate) fn swapchain_image_usage(
    supported: vk::ImageUsageFlags,
    screenshot_usage: bool,
) -> vk::ImageUsageFlags {
    let wanted = if screenshot_usage {
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC
    } else {
        vk::ImageUsageFlags::COLOR_ATTACHMENT
    };
    (wanted & supported) | vk::ImageUsageFlags::COLOR_ATTACHMENT
}

impl Swapchain {
    /// Creates the window's swapchain number `generation` for its current pixel size,
    /// retiring `old` (which the caller destroys later). Returns `None` when the window
    /// has no area (minimised). `srgb_only`: see [`offered_formats`].
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        gpu: &Gpu,
        pixel_size: (u32, u32),
        policy: PresentPolicy,
        old: vk::SwapchainKHR,
        generation: u32,
        srgb_only: bool,
        min_images: Option<u32>,
        present_mode_override: Option<vk::PresentModeKHR>,
        frames_ahead_hint: u64,
        screenshot_usage: bool,
    ) -> Result<Option<Swapchain>, Error> {
        let sf = &gpu.instance.surface_fn;
        // SAFETY: plain queries on a live physical device and surface.
        let (caps, modes) = unsafe {
            (
                sf.get_physical_device_surface_capabilities(gpu.physical, gpu.surface)
                    .ctx("vkGetPhysicalDeviceSurfaceCapabilitiesKHR")?,
                sf.get_physical_device_surface_present_modes(gpu.physical, gpu.surface)
                    .ctx("vkGetPhysicalDeviceSurfacePresentModesKHR")?,
            )
        };
        let extent = if caps.current_extent.width == u32::MAX {
            vk::Extent2D {
                width: pixel_size
                    .0
                    .clamp(caps.min_image_extent.width, caps.max_image_extent.width),
                height: pixel_size
                    .1
                    .clamp(caps.min_image_extent.height, caps.max_image_extent.height),
            }
        } else {
            caps.current_extent
        };
        if extent.width == 0 || extent.height == 0 {
            return Ok(None);
        }
        let formats = offered_formats(&gpu.instance, gpu.physical, gpu.surface, srgb_only)?;
        let format = choose_format(&formats).map_err(Error::Unsupported)?;
        let present_mode = present_mode_override
            .filter(|m| modes.contains(m))
            .or_else(|| {
                policy
                    .preference()
                    .iter()
                    .copied()
                    .find(|m| modes.contains(m))
            })
            .unwrap_or(vk::PresentModeKHR::FIFO);
        let target_images = min_images.unwrap_or_else(|| default_image_count(policy, frames_ahead_hint));
        let mut image_count = caps.min_image_count.max(target_images);
        if caps.max_image_count != 0 {
            image_count = image_count.min(caps.max_image_count);
        }
        if generation == 1 {
            eprintln!(
                "[gpu] surface caps: images {}..={}, modes {:?}",
                caps.min_image_count, caps.max_image_count, modes
            );
        }
        let composite = [
            vk::CompositeAlphaFlagsKHR::OPAQUE,
            vk::CompositeAlphaFlagsKHR::INHERIT,
            vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
            vk::CompositeAlphaFlagsKHR::POST_MULTIPLIED,
        ]
        .into_iter()
        .find(|&a| caps.supported_composite_alpha.contains(a))
        .unwrap_or(vk::CompositeAlphaFlagsKHR::OPAQUE);
        // Keep swapchain usage minimal (`COLOR_ATTACHMENT` only by default, adding
        // `TRANSFER_SRC` only when screenshots/readbacks are requested) so Wayland/PRIME
        // drivers can pick compressed/direct-scanout modifiers without transfer constraints.
        let usage = swapchain_image_usage(caps.supported_usage_flags, screenshot_usage);

        // With swapchain_maintenance1, query modes compatible with `present_mode` so VSync
        // toggles can switch present modes at vkQueuePresentKHR without recreating the swapchain.
        let compatible_modes =
            if gpu.caps().swapchain_maintenance != crate::device::SwapchainMaintenance::None {
                query_compatible_present_modes(gpu, present_mode, &modes)
            } else {
                Vec::new()
            };
        let mut modes_info =
            vk::SwapchainPresentModesCreateInfoKHR::default().present_modes(&compatible_modes);

        let mut info = vk::SwapchainCreateInfoKHR::default()
            .surface(gpu.surface)
            .min_image_count(image_count)
            .image_format(format.format)
            .image_color_space(format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(usage)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(composite)
            .present_mode(present_mode)
            .clipped(true)
            .old_swapchain(old);
        if compatible_modes.len() > 1 {
            info = info.push(&mut modes_info);
        }
        // SAFETY: valid create info for this surface; `old` is a live swapchain of it or null.
        let raw = unsafe { gpu.swapchain_fn.create_swapchain(&info, None) }
            .ctx("vkCreateSwapchainKHR")?;
        let mut sc = Swapchain {
            raw,
            generation,
            format: format.format,
            extent,
            present_mode,
            compatible_modes,
            readable: usage.contains(vk::ImageUsageFlags::TRANSFER_SRC),
            images: Vec::new(),
            views: Vec::new(),
            render_done: Vec::new(),
        };
        if let Err(e) = sc.create_image_objects(gpu) {
            // SAFETY: nothing has used the new swapchain yet.
            unsafe { sc.destroy(gpu) };
            return Err(e);
        }
        Ok(Some(sc))
    }

    fn create_image_objects(&mut self, gpu: &Gpu) -> Result<(), Error> {
        let d = &gpu.device;
        // SAFETY: plain query on a live swapchain; views and semaphores are destroyed in
        // destroy().
        unsafe {
            self.images = gpu
                .swapchain_fn
                .get_swapchain_images(self.raw)
                .ctx("vkGetSwapchainImagesKHR")?;
            for &image in &self.images {
                let info = vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(self.format)
                    .subresource_range(COLOR_RANGE);
                self.views
                    .push(d.create_image_view(&info, None).ctx("vkCreateImageView")?);
                self.render_done.push(
                    d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
                        .ctx("vkCreateSemaphore")?,
                );
            }
        }
        Ok(())
    }

    /// # Safety
    /// No submitted or pending work may still use the swapchain's images or semaphores.
    pub unsafe fn destroy(&mut self, gpu: &Gpu) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            for v in self.views.drain(..) {
                gpu.device.destroy_image_view(v, None);
            }
            for s in self.render_done.drain(..) {
                gpu.device.destroy_semaphore(s, None);
            }
            gpu.swapchain_fn.destroy_swapchain(self.raw, None);
        }
        self.images.clear();
        self.raw = vk::SwapchainKHR::null();
    }
}

/// Queries present modes compatible with `present_mode` on this surface using
/// `VK_KHR_get_surface_capabilities2` + `VK_KHR/EXT_surface_maintenance1`.
fn query_compatible_present_modes(
    gpu: &Gpu,
    present_mode: vk::PresentModeKHR,
    offered: &[vk::PresentModeKHR],
) -> Vec<vk::PresentModeKHR> {
    let Some(caps2_fn) = &gpu.instance.surface_caps2_fn else {
        return Vec::new();
    };
    let mut mode_in = vk::SurfacePresentModeKHR::default().present_mode(present_mode);
    let info = vk::PhysicalDeviceSurfaceInfo2KHR::default()
        .surface(gpu.surface)
        .push(&mut mode_in);
    let mut compat = vk::SurfacePresentModeCompatibilityKHR::default();
    let mut caps2 = vk::SurfaceCapabilities2KHR::default().push(&mut compat);
    // SAFETY: VK_KHR_get_surface_capabilities2 + surface_maintenance1 are enabled whenever
    // swapchain_maintenance != None.
    if unsafe { caps2_fn.get_physical_device_surface_capabilities2(gpu.physical, &info, &mut caps2) }
        .is_err()
        || compat.present_mode_count == 0
    {
        return Vec::new();
    }
    let mut list = vec![vk::PresentModeKHR::FIFO; compat.present_mode_count as usize];
    let mut mode_in2 = vk::SurfacePresentModeKHR::default().present_mode(present_mode);
    let info2 = vk::PhysicalDeviceSurfaceInfo2KHR::default()
        .surface(gpu.surface)
        .push(&mut mode_in2);
    let mut compat2 = vk::SurfacePresentModeCompatibilityKHR::default().present_modes(&mut list);
    let mut caps2_b = vk::SurfaceCapabilities2KHR::default().push(&mut compat2);
    // SAFETY: `list` has `present_mode_count` elements; valid pointers for the call.
    if unsafe {
        caps2_fn.get_physical_device_surface_capabilities2(gpu.physical, &info2, &mut caps2_b)
    }
    .is_err()
    {
        return Vec::new();
    }
    let count = compat2.present_mode_count as usize;
    list.truncate(count);
    // Restrict to core KHR present modes we actually use (drivers may also report
    // extension-gated modes such as FIFO_LATEST_READY_KHR without the feature enabled).
    list.retain(|m| {
        offered.contains(m)
            && matches!(
                *m,
                vk::PresentModeKHR::IMMEDIATE
                    | vk::PresentModeKHR::MAILBOX
                    | vk::PresentModeKHR::FIFO
                    | vk::PresentModeKHR::FIFO_RELAXED
            )
    });
    if !list.contains(&present_mode) {
        list.push(present_mode);
    }
    list
}

/// The colour aspect of mip 0, layer 0: every swapchain image.
pub const COLOR_RANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(format: vk::Format, color_space: vk::ColorSpaceKHR) -> vk::SurfaceFormatKHR {
        vk::SurfaceFormatKHR {
            format,
            color_space,
        }
    }

    #[test]
    fn only_unorm_in_the_srgb_colour_space_is_chosen() {
        let srgb = vk::ColorSpaceKHR::SRGB_NONLINEAR;
        let both = [
            offer(vk::Format::R8G8B8A8_SRGB, srgb),
            offer(vk::Format::R8G8B8A8_UNORM, srgb),
            offer(vk::Format::B8G8R8A8_SRGB, srgb),
            offer(vk::Format::B8G8R8A8_UNORM, srgb),
        ];
        // BGRA first, wherever it is in the list.
        assert_eq!(
            choose_format(&both).unwrap().format,
            vk::Format::B8G8R8A8_UNORM
        );
        assert_eq!(
            choose_format(&both[..2]).unwrap().format,
            vk::Format::R8G8B8A8_UNORM
        );
    }

    #[test]
    fn a_surface_without_one_is_refused_with_what_it_offers() {
        let srgb = vk::ColorSpaceKHR::SRGB_NONLINEAR;
        // Only sRGB formats: the first of them is not taken instead.
        let only_srgb = [
            offer(vk::Format::B8G8R8A8_SRGB, srgb),
            offer(vk::Format::R8G8B8A8_SRGB, srgb),
        ];
        let why = choose_format(&only_srgb).unwrap_err();
        assert!(why.contains("B8G8R8A8_SRGB in SRGB_NONLINEAR"), "{why}");
        // UNORM in another colour space is not display-encoded sRGB.
        let hdr = [offer(
            vk::Format::B8G8R8A8_UNORM,
            vk::ColorSpaceKHR::EXTENDED_SRGB_LINEAR_EXT,
        )];
        assert!(choose_format(&hdr).is_err());
        assert!(
            choose_format(&[])
                .unwrap_err()
                .contains("no surface formats")
        );
        let many = [offer(vk::Format::A2B10G10R10_UNORM_PACK32, srgb); 8];
        assert!(choose_format(&many).unwrap_err().contains("and 2 more"));
    }

    #[test]
    fn default_image_count_gives_four_only_for_no_vsync_lookahead() {
        assert_eq!(default_image_count(PresentPolicy::VSync, 0), 3);
        assert_eq!(default_image_count(PresentPolicy::VSync, 1), 3);
        assert_eq!(default_image_count(PresentPolicy::NoVSync, 0), 3);
        assert_eq!(default_image_count(PresentPolicy::NoVSync, 1), 4);
    }

    #[test]
    fn swapchain_usage_omits_transfer_src_unless_requested() {
        let all = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        assert_eq!(
            swapchain_image_usage(all, false),
            vk::ImageUsageFlags::COLOR_ATTACHMENT
        );
        assert_eq!(
            swapchain_image_usage(all, true),
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC
        );
        assert_eq!(
            swapchain_image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT, true),
            vk::ImageUsageFlags::COLOR_ATTACHMENT
        );
    }
}
