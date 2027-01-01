use ash::vk;
use ash::vk::TaggedStructure;

use crate::device::Gpu;
use crate::instance::Instance;
use crate::{Error, VkContext};

/// Which presentation backend the user asked for (`--present-backend`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PresentBackendChoice {
    /// What suits the driver: windowed and maximised on Intel's Windows driver, DXGI
    /// flip-discard (`IDXGISwapChain3`), else Windows 11 Composition presentation
    /// (`IPresentationManager`), else Vulkan WSI. Always Vulkan WSI in fullscreen, on other
    /// drivers and on other platforms.
    #[default]
    Auto,
    /// Windows 11 zero-copy Composition presentation (`IPresentationManager`).
    Composition,
    /// Windows DXGI flip-discard (`IDXGISwapChain3`, with tearing support).
    Dxgi,
    /// Standard Vulkan WSI (`VkSwapchainKHR`).
    Vulkan,
}

impl PresentBackendChoice {
    pub fn name(self) -> &'static str {
        match self {
            PresentBackendChoice::Auto => "auto",
            PresentBackendChoice::Composition => "comp",
            PresentBackendChoice::Dxgi => "dxgi",
            PresentBackendChoice::Vulkan => "vulkan",
        }
    }
}

/// The presentation backend currently driving the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PresentBackend {
    #[default]
    Vulkan,
    Composition,
    Dxgi,
}

impl PresentBackend {
    pub fn name(self) -> &'static str {
        match self {
            PresentBackend::Vulkan => "vulkan",
            PresentBackend::Composition => "composition",
            PresentBackend::Dxgi => "dxgi",
        }
    }

    /// Whether this backend presents through Windows' flip model (no GDI Blt copy).
    pub fn is_windows_flip(self) -> bool {
        matches!(self, PresentBackend::Composition | PresentBackend::Dxgi)
    }
}

/// The user-facing presentation choice; the frame limiter and governor sit on top of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentPolicy {
    /// FIFO: no tearing, paced by the display.
    VSync,
    /// IMMEDIATE (tearing), else MAILBOX, else FIFO: vanilla's no-vsync order. Without
    /// tearing ([`crate::FrameLoop::set_tearing`]): MAILBOX, else FIFO.
    NoVSync,
}

impl PresentPolicy {
    /// The present modes that serve this policy, the best first. `tearing`: whether a
    /// frame may replace the one before in the middle of a refresh. Without it only
    /// whole frames are shown, so IMMEDIATE is never taken, not even as a last resort.
    pub(crate) fn preference(self, tearing: bool) -> &'static [vk::PresentModeKHR] {
        match (self, tearing) {
            (PresentPolicy::VSync, _) => &[vk::PresentModeKHR::FIFO],
            (PresentPolicy::NoVSync, true) => &[
                vk::PresentModeKHR::IMMEDIATE,
                vk::PresentModeKHR::MAILBOX,
                vk::PresentModeKHR::FIFO,
            ],
            (PresentPolicy::NoVSync, false) => {
                &[vk::PresentModeKHR::MAILBOX, vk::PresentModeKHR::FIFO]
            }
        }
    }
}

/// How a swapchain comes to present in another mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModeChange {
    /// It does already.
    None,
    /// From a present on, as it is.
    Inline(vk::PresentModeKHR),
    /// Not at all: a new one has to be made, which takes the best mode the surface offers.
    Rebuild,
}

impl ModeChange {
    /// From `current` to `wanted`, the policy's best mode, for a swapchain that can go
    /// over to the `compatible` modes. A mode the policy likes less is no answer, even one
    /// the swapchain has: every policy ends with FIFO, which is VSync.
    pub(crate) fn to(
        wanted: vk::PresentModeKHR,
        current: vk::PresentModeKHR,
        compatible: &[vk::PresentModeKHR],
    ) -> ModeChange {
        if wanted == current {
            ModeChange::None
        } else if compatible.contains(&wanted) {
            ModeChange::Inline(wanted)
        } else {
            ModeChange::Rebuild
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

/// Maximum number of in-flight presentation timing queries per swapchain.
pub(crate) const TIMING_QUEUE_SIZE: u32 = 16;

/// Display refresh timing learned from `VK_EXT_present_timing`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayTiming {
    /// Nominal (or VRR minimum) refresh cycle duration in nanoseconds (0: unknown).
    pub refresh_duration_ns: u64,
    /// Refresh interval granularity in nanoseconds (`u64::MAX`: continuous VRR,
    /// `== refresh_duration_ns`: fixed refresh, `0`: unknown).
    pub refresh_interval_ns: u64,
    /// Whether the swapchain is currently operating in variable refresh rate mode.
    pub vrr: bool,
}

impl DisplayTiming {
    pub fn from_raw(refresh_duration_ns: u64, refresh_interval_ns: u64) -> Self {
        Self {
            refresh_duration_ns,
            refresh_interval_ns,
            vrr: is_vrr_timing(refresh_duration_ns, refresh_interval_ns),
        }
    }

    /// Nominal (or VRR maximum) refresh rate in hertz, if known.
    pub fn refresh_hz(self) -> Option<f64> {
        (self.refresh_duration_ns > 0).then_some(1e9 / self.refresh_duration_ns as f64)
    }
}

/// Whether `VkSwapchainTimingPropertiesEXT` indicates Variable Refresh Rate mode.
/// Per `VK_EXT_present_timing`: `refreshInterval == u64::MAX` signals continuous VRR and
/// `0 < refreshInterval < refreshDuration` signals discrete-step adaptive refresh; equal
/// values are fixed refresh and `0` means unknown.
pub(crate) fn is_vrr_timing(refresh_duration_ns: u64, refresh_interval_ns: u64) -> bool {
    refresh_duration_ns > 0
        && (refresh_interval_ns == u64::MAX
            || (refresh_interval_ns > 0 && refresh_interval_ns < refresh_duration_ns))
}

/// Per-swapchain `VK_EXT_present_timing` state.
pub(crate) struct PresentTimingState {
    pub time_domain: vk::TimeDomainKHR,
    pub time_domain_id: u64,
    pub time_domains_counter: u64,
    pub timing_properties_counter: u64,
    pub display_timing: DisplayTiming,
    pub timing_ready: bool,
    pub query_stages: vk::PresentStageFlagsEXT,
    pub in_flight: u32,
    pub last_display_time_ns: Option<u64>,
    pub last_time_domain_id: u64,
}

impl PresentTimingState {
    /// Refreshes `VkSwapchainTimingPropertiesEXT` from the driver (no-op if not ready yet).
    pub fn refresh_timing_properties(&mut self, gpu: &Gpu, swapchain: vk::SwapchainKHR) {
        let Some(pt) = &gpu.present_timing_fn else {
            return;
        };
        let mut props = vk::SwapchainTimingPropertiesEXT::default();
        let mut counter = 0u64;
        // SAFETY: `swapchain` is live, created with `PRESENT_TIMING_EXT`, and the extension
        // is enabled on `gpu`.
        let res = unsafe {
            (pt.fp().get_swapchain_timing_properties_ext)(
                pt.device(),
                swapchain,
                &mut props,
                &mut counter,
            )
        };
        if res == vk::Result::SUCCESS {
            self.display_timing =
                DisplayTiming::from_raw(props.refresh_duration, props.refresh_interval);
            self.timing_properties_counter = counter;
            self.timing_ready = true;
        }
    }

    /// Refreshes the preferred time domain id when `time_domains_counter` changes.
    pub fn refresh_time_domains(&mut self, gpu: &Gpu, swapchain: vk::SwapchainKHR) -> bool {
        let Some((domain, id, counter)) = query_preferred_time_domain(gpu, swapchain) else {
            return false;
        };
        if id != self.time_domain_id {
            self.last_display_time_ns = None;
        }
        self.time_domain = domain;
        self.time_domain_id = id;
        self.time_domains_counter = counter;
        true
    }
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
    /// Created with `VK_SWAPCHAIN_CREATE_PRESENT_ID_2_BIT_KHR`.
    pub present_id2: bool,
    /// Created with `VK_SWAPCHAIN_CREATE_PRESENT_WAIT_2_BIT_KHR`.
    pub present_wait2: bool,
    /// Active `VK_EXT_present_timing` state on this swapchain, if supported and enabled.
    pub present_timing: Option<PresentTimingState>,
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

/// Most frames DXGI may queue before the frame-latency waitable holds the next one back.
/// VSync queues `frames_ahead + 1`, at most 2; without VSync, one fewer than the
/// `buffer_count` backbuffers, at most 2.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn dxgi_max_latency(policy: PresentPolicy, frames_ahead: u64, buffer_count: u32) -> u32 {
    match policy {
        PresentPolicy::VSync if frames_ahead == 0 => 1,
        PresentPolicy::VSync => 2,
        PresentPolicy::NoVSync => buffer_count.saturating_sub(1).clamp(1, 2),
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
        tearing: bool,
        old: vk::SwapchainKHR,
        generation: u32,
        srgb_only: bool,
        min_images: Option<u32>,
        present_mode_override: Option<vk::PresentModeKHR>,
        frames_ahead_hint: u64,
        screenshot_usage: bool,
        present_timing_enabled: bool,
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
                    .preference(tearing)
                    .iter()
                    .copied()
                    .find(|m| modes.contains(m))
            })
            .unwrap_or(vk::PresentModeKHR::FIFO);
        let target_images =
            min_images.unwrap_or_else(|| default_image_count(policy, frames_ahead_hint));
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

        // Query surface capabilities for present_id2, present_wait2, and present_timing.
        let surf_present = query_surface_present_caps(gpu, present_timing_enabled);
        let mut create_flags = vk::SwapchainCreateFlagsKHR::empty();
        if surf_present.present_id2 {
            create_flags |= vk::SwapchainCreateFlagsKHR::PRESENT_ID_2;
        }
        if surf_present.present_wait2 {
            create_flags |= vk::SwapchainCreateFlagsKHR::PRESENT_WAIT_2;
        }
        if surf_present.present_timing {
            create_flags |= vk::SwapchainCreateFlagsKHR::PRESENT_TIMING_EXT;
        }

        let mut info = vk::SwapchainCreateInfoKHR::default()
            .flags(create_flags)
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
        let present_timing = if surf_present.present_timing {
            init_present_timing(gpu, raw, surf_present.present_stage_queries)
        } else {
            None
        };
        let mut sc = Swapchain {
            raw,
            generation,
            format: format.format,
            extent,
            present_mode,
            compatible_modes,
            present_id2: surf_present.present_id2,
            present_wait2: surf_present.present_wait2,
            present_timing,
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
    if unsafe {
        caps2_fn.get_physical_device_surface_capabilities2(gpu.physical, &info, &mut caps2)
    }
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

#[derive(Clone, Copy, Debug, Default)]
struct SurfacePresentCaps {
    present_id2: bool,
    present_wait2: bool,
    present_timing: bool,
    present_stage_queries: vk::PresentStageFlagsEXT,
}

/// Queries per-surface support for `present_id2`, `present_wait2`, and `present_timing`
/// via `vkGetPhysicalDeviceSurfaceCapabilities2KHR`.
fn query_surface_present_caps(gpu: &Gpu, present_timing_enabled: bool) -> SurfacePresentCaps {
    let Some(caps2_fn) = &gpu.instance.surface_caps2_fn else {
        return SurfacePresentCaps::default();
    };
    let dc = gpu.caps();
    let want_id2 = dc.present_id2;
    let want_wait2 = dc.present_wait2 && gpu.present_wait2_fn.is_some();
    let want_timing =
        present_timing_enabled && dc.present_timing && gpu.present_timing_fn.is_some();
    if !want_id2 && !want_wait2 && !want_timing {
        return SurfacePresentCaps::default();
    }
    let info = vk::PhysicalDeviceSurfaceInfo2KHR::default().surface(gpu.surface);
    let mut id2_caps = vk::SurfaceCapabilitiesPresentId2KHR::default();
    let mut wait2_caps = vk::SurfaceCapabilitiesPresentWait2KHR::default();
    let mut timing_caps = vk::PresentTimingSurfaceCapabilitiesEXT::default();
    let mut caps2 = vk::SurfaceCapabilities2KHR::default();
    if want_id2 {
        caps2 = caps2.push(&mut id2_caps);
    }
    if want_wait2 {
        caps2 = caps2.push(&mut wait2_caps);
    }
    if want_timing {
        caps2 = caps2.push(&mut timing_caps);
    }
    // SAFETY: every chained capabilities struct corresponds to an enabled device extension
    // and `VK_KHR_get_surface_capabilities2` is enabled on the instance.
    if unsafe {
        caps2_fn.get_physical_device_surface_capabilities2(gpu.physical, &info, &mut caps2)
    }
    .is_err()
    {
        return SurfacePresentCaps::default();
    }
    let present_id2 = want_id2 && id2_caps.present_id2_supported == vk::TRUE;
    let present_wait2 = present_id2 && want_wait2 && wait2_caps.present_wait2_supported == vk::TRUE;
    let query_stages = choose_query_stages(timing_caps.present_stage_queries);
    let present_timing =
        want_timing && timing_caps.present_timing_supported == vk::TRUE && !query_stages.is_empty();
    SurfacePresentCaps {
        present_id2,
        present_wait2,
        present_timing,
        present_stage_queries: query_stages,
    }
}

/// Picks the presentation stages to query: the best available display scanout stage plus
/// `QUEUE_OPERATIONS_END` when also supported (for queue-to-display latency measurement).
pub(crate) fn choose_query_stages(supported: vk::PresentStageFlagsEXT) -> vk::PresentStageFlagsEXT {
    let display = if supported.contains(vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_VISIBLE) {
        vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_VISIBLE
    } else if supported.contains(vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_OUT) {
        vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_OUT
    } else if supported.contains(vk::PresentStageFlagsEXT::REQUEST_DEQUEUED) {
        vk::PresentStageFlagsEXT::REQUEST_DEQUEUED
    } else if supported.contains(vk::PresentStageFlagsEXT::QUEUE_OPERATIONS_END) {
        vk::PresentStageFlagsEXT::QUEUE_OPERATIONS_END
    } else {
        vk::PresentStageFlagsEXT::empty()
    };
    if display.is_empty() {
        return display;
    }
    if supported.contains(vk::PresentStageFlagsEXT::QUEUE_OPERATIONS_END) {
        display | vk::PresentStageFlagsEXT::QUEUE_OPERATIONS_END
    } else {
        display
    }
}

/// Picks the preferred time domain from the swapchain's reported list, preferring host
/// monotonic clocks (matching `Instant::now()`) and then swapchain-local monotonic domains.
pub(crate) fn choose_time_domain(
    domains: &[vk::TimeDomainKHR],
    ids: &[u64],
) -> Option<(vk::TimeDomainKHR, u64)> {
    let n = domains.len().min(ids.len());
    if n == 0 {
        return None;
    }
    let priority = [
        vk::TimeDomainKHR::CLOCK_MONOTONIC,
        vk::TimeDomainKHR::QUERY_PERFORMANCE_COUNTER,
        vk::TimeDomainKHR::CLOCK_MONOTONIC_RAW,
        vk::TimeDomainKHR::SWAPCHAIN_LOCAL_EXT,
        vk::TimeDomainKHR::PRESENT_STAGE_LOCAL_EXT,
        vk::TimeDomainKHR::DEVICE,
    ];
    for wanted in priority {
        if let Some(i) = domains[..n].iter().position(|&d| d == wanted) {
            return Some((domains[i], ids[i]));
        }
    }
    Some((domains[0], ids[0]))
}

fn query_preferred_time_domain(
    gpu: &Gpu,
    swapchain: vk::SwapchainKHR,
) -> Option<(vk::TimeDomainKHR, u64, u64)> {
    let pt = gpu.present_timing_fn.as_ref()?;
    let mut props = vk::SwapchainTimeDomainPropertiesEXT::default();
    let mut counter = 0u64;
    // SAFETY: `swapchain` is live and `VK_EXT_present_timing` is enabled.
    let res = unsafe {
        (pt.fp().get_swapchain_time_domain_properties_ext)(
            pt.device(),
            swapchain,
            &mut props,
            &mut counter,
        )
    };
    if (res != vk::Result::SUCCESS && res != vk::Result::INCOMPLETE) || props.time_domain_count == 0
    {
        return None;
    }
    let count = props.time_domain_count as usize;
    let mut domains = vec![vk::TimeDomainKHR::default(); count];
    let mut ids = vec![0u64; count];
    let mut props2 = vk::SwapchainTimeDomainPropertiesEXT {
        time_domain_count: props.time_domain_count,
        p_time_domains: domains.as_mut_ptr(),
        p_time_domain_ids: ids.as_mut_ptr(),
        ..vk::SwapchainTimeDomainPropertiesEXT::default()
    };
    // SAFETY: `domains` and `ids` have `time_domain_count` elements for the call.
    let res2 = unsafe {
        (pt.fp().get_swapchain_time_domain_properties_ext)(
            pt.device(),
            swapchain,
            &mut props2,
            &mut counter,
        )
    };
    if res2 != vk::Result::SUCCESS && res2 != vk::Result::INCOMPLETE {
        return None;
    }
    let actual = (props2.time_domain_count as usize).min(count);
    let (domain, id) = choose_time_domain(&domains[..actual], &ids[..actual])?;
    Some((domain, id, counter))
}

fn init_present_timing(
    gpu: &Gpu,
    swapchain: vk::SwapchainKHR,
    query_stages: vk::PresentStageFlagsEXT,
) -> Option<PresentTimingState> {
    let pt = gpu.present_timing_fn.as_ref()?;
    // SAFETY: `swapchain` was created with `VK_SWAPCHAIN_CREATE_PRESENT_TIMING_BIT_EXT`.
    let qres = unsafe {
        (pt.fp().set_swapchain_present_timing_queue_size_ext)(
            pt.device(),
            swapchain,
            TIMING_QUEUE_SIZE,
        )
    };
    if qres != vk::Result::SUCCESS && qres != vk::Result::NOT_READY {
        return None;
    }
    let (time_domain, time_domain_id, time_domains_counter) =
        query_preferred_time_domain(gpu, swapchain)?;
    let mut state = PresentTimingState {
        time_domain,
        time_domain_id,
        time_domains_counter,
        timing_properties_counter: 0,
        display_timing: DisplayTiming::default(),
        timing_ready: false,
        query_stages,
        in_flight: 0,
        last_display_time_ns: None,
        last_time_domain_id: time_domain_id,
    };
    state.refresh_timing_properties(gpu, swapchain);
    Some(state)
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
    fn without_tearing_only_whole_frames_are_shown() {
        use vk::PresentModeKHR as M;
        assert_eq!(
            PresentPolicy::NoVSync.preference(true),
            [M::IMMEDIATE, M::MAILBOX, M::FIFO]
        );
        assert_eq!(
            PresentPolicy::NoVSync.preference(false),
            [M::MAILBOX, M::FIFO]
        );
        for tearing in [true, false] {
            assert_eq!(PresentPolicy::VSync.preference(tearing), [M::FIFO]);
        }
    }

    #[test]
    fn a_swapchain_that_only_does_vsync_is_replaced_when_vsync_goes_off() {
        use vk::PresentModeKHR as M;
        let off = |tearing| PresentPolicy::NoVSync.preference(tearing)[0];
        // Its only mode is among those without VSync too, as the last resort.
        assert_eq!(
            ModeChange::to(off(true), M::FIFO, &[M::FIFO]),
            ModeChange::Rebuild
        );
        assert_eq!(ModeChange::to(off(true), M::FIFO, &[]), ModeChange::Rebuild);
        // Within the swapchain where it can.
        let all = [M::FIFO, M::MAILBOX, M::IMMEDIATE];
        assert_eq!(
            ModeChange::to(off(true), M::FIFO, &all),
            ModeChange::Inline(M::IMMEDIATE)
        );
        assert_eq!(
            ModeChange::to(off(false), M::FIFO, &all),
            ModeChange::Inline(M::MAILBOX)
        );
        // And back; or nothing to do, whatever else it can.
        let on = PresentPolicy::VSync.preference(true)[0];
        assert_eq!(
            ModeChange::to(on, M::IMMEDIATE, &all),
            ModeChange::Inline(M::FIFO)
        );
        assert_eq!(ModeChange::to(on, M::FIFO, &all), ModeChange::None);
        assert_eq!(ModeChange::to(on, M::FIFO, &[]), ModeChange::None);
    }

    #[test]
    fn default_image_count_gives_four_only_for_no_vsync_lookahead() {
        assert_eq!(default_image_count(PresentPolicy::VSync, 0), 3);
        assert_eq!(default_image_count(PresentPolicy::VSync, 1), 3);
        assert_eq!(default_image_count(PresentPolicy::NoVSync, 0), 3);
        assert_eq!(default_image_count(PresentPolicy::NoVSync, 1), 4);
    }

    #[test]
    fn dxgi_latency_follows_frames_ahead_under_vsync() {
        // VRR auto-cap starts and stops within VSync (0 and 1 frames ahead).
        assert_eq!(dxgi_max_latency(PresentPolicy::VSync, 0, 3), 1);
        assert_eq!(dxgi_max_latency(PresentPolicy::VSync, 1, 3), 2);
        assert_eq!(dxgi_max_latency(PresentPolicy::VSync, u64::MAX, 3), 2);
        // Without VSync only the backbuffers count.
        assert_eq!(dxgi_max_latency(PresentPolicy::NoVSync, 0, 3), 2);
        assert_eq!(dxgi_max_latency(PresentPolicy::NoVSync, 1, 3), 2);
        assert_eq!(dxgi_max_latency(PresentPolicy::NoVSync, 0, 1), 1);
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

    #[test]
    fn vrr_detection_follows_present_timing_spec() {
        let hz_240 = 4_166_667;
        // Fixed refresh: refresh_interval == refresh_duration.
        assert!(!is_vrr_timing(hz_240, hz_240));
        // Unknown: either field zero.
        assert!(!is_vrr_timing(0, 0));
        assert!(!is_vrr_timing(0, u64::MAX));
        assert!(!is_vrr_timing(hz_240, 0));
        // Continuous VRR: refresh_interval == u64::MAX.
        assert!(is_vrr_timing(hz_240, u64::MAX));
        // Stepped adaptive refresh: 0 < refresh_interval < refresh_duration.
        assert!(is_vrr_timing(hz_240, 1_000_000));
        // Refresh Hz conversion.
        let dt = DisplayTiming::from_raw(16_666_667, u64::MAX);
        assert!(dt.vrr);
        assert!((dt.refresh_hz().unwrap() - 60.0).abs() < 0.01);
        assert_eq!(DisplayTiming::default().refresh_hz(), None);
    }

    #[test]
    fn preferred_time_domain_favors_host_monotonic_clock() {
        let domains = [
            vk::TimeDomainKHR::DEVICE,
            vk::TimeDomainKHR::SWAPCHAIN_LOCAL_EXT,
            vk::TimeDomainKHR::CLOCK_MONOTONIC,
        ];
        let ids = [10, 20, 30];
        assert_eq!(
            choose_time_domain(&domains, &ids),
            Some((vk::TimeDomainKHR::CLOCK_MONOTONIC, 30))
        );
        assert_eq!(
            choose_time_domain(&domains[..2], &ids[..2]),
            Some((vk::TimeDomainKHR::SWAPCHAIN_LOCAL_EXT, 20))
        );
        assert_eq!(choose_time_domain(&[], &[]), None);
    }

    #[test]
    fn query_stages_pick_best_display_stage_plus_queue_end() {
        let all = vk::PresentStageFlagsEXT::QUEUE_OPERATIONS_END
            | vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_OUT
            | vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_VISIBLE;
        assert_eq!(
            choose_query_stages(all),
            vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_VISIBLE
                | vk::PresentStageFlagsEXT::QUEUE_OPERATIONS_END
        );
        assert_eq!(
            choose_query_stages(vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_OUT),
            vk::PresentStageFlagsEXT::IMAGE_FIRST_PIXEL_OUT
        );
        assert_eq!(
            choose_query_stages(vk::PresentStageFlagsEXT::empty()),
            vk::PresentStageFlagsEXT::empty()
        );
    }
}
