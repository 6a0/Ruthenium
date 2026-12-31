//! Windows flip-model presentation backends for Vulkan rendering:
//!
//! 1. **DXGI Flip-Discard (`IDXGISwapChain3`, Windows 10 & 11, default):** flip-model
//!    swapchain with `DXGI_SWAP_EFFECT_FLIP_DISCARD`,
//!    `DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT`, and
//!    `DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING`, using a ring of Vulkan-writable shared
//!    `ID3D11Texture2D` buffers copied GPU-side into the current DXGI backbuffer. Promotes
//!    windowed, maximised, and borderless fullscreen into `Hardware Composed: Independent
//!    Flip` with explicit tearing support.
//! 2. **Composition (`IPresentationManager`, Windows 11+ fallback / `--present-backend
//!    composition`):** zero-copy presentation of shared `ID3D11Texture2D` buffers imported
//!    into Vulkan via `VK_KHR_external_memory_win32`, synchronised GPU-to-GPU via a shared
//!    `ID3D11Fence` imported as a Vulkan timeline semaphore
//!    (`VK_KHR_external_semaphore_win32`), with retiring-fence VSync pacing and display-timing
//!    statistics.
//!
//! `dcomp.dll` entry points (`CreatePresentationFactory`, `DCompositionCreateDevice2`,
//! `DCompositionCreateSurfaceHandle`) are loaded dynamically from System32 so the binary
//! starts cleanly on Windows 10 where `CreatePresentationFactory` does not exist.

#![cfg(windows)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use ash::vk;
use ash::vk::{Handle, TaggedStructure};
use windows::Win32::Foundation::{
    CloseHandle, DXGI_STATUS_OCCLUDED, FreeLibrary, GENERIC_ALL, HANDLE, HMODULE, HWND, LUID,
    PRESENTATION_ERROR_LOST, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Graphics::CompositionSwapchain::{
    IIndependentFlipFramePresentStatistics, IPresentationBuffer, IPresentationFactory,
    IPresentationManager, IPresentationSurface, PresentStatisticsKind_IndependentFlipFrame,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_FENCE_FLAG_SHARED, D3D11_RESOURCE_MISC_SHARED,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device, ID3D11Device5, ID3D11DeviceContext,
    ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    COMPOSITIONOBJECT_READ, COMPOSITIONOBJECT_WRITE, IDCompositionDesktopDevice,
    IDCompositionTarget, IDCompositionVisual2,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET, DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_MWA_NO_ALT_ENTER,
    DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, DXGI_RGBA, DXGI_SCALING_NONE,
    DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter1, IDXGIDevice, IDXGIFactory4, IDXGIFactory5,
    IDXGIOutput, IDXGIResource1, IDXGISwapChain1, IDXGISwapChain3,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows_core::{GUID, HRESULT, IUnknown, Interface, PCSTR, PCWSTR};

use crate::device::Gpu;
use crate::memory::{MemoryUse, ranked_types};
use crate::swapchain::{
    COLOR_RANGE, DisplayTiming, PresentBackend, PresentBackendChoice, PresentPolicy,
};

/// Buffer count for `IPresentationManager`: 1 on screen, 1 queued for next refresh, 1 being
/// rendered by Vulkan, and 1 immediately available so uncapped rendering never stalls.
const COMP_BUFFER_COUNT: usize = 4;

/// Shared staging textures for `WinDxgi`: 1 being copied by D3D11, 1 being rendered by
/// Vulkan, and 1 ready for the next frame.
const DXGI_STAGING_COUNT: usize = 3;

/// DXGI flip-discard backbuffer count: triple-buffered (1 displaying, 1 flipping/copying,
/// 1 free) keeps VRAM and frame-latency queuing minimal.
const DXGI_BACKBUFFER_COUNT: u32 = 3;

/// `COMPOSITIONOBJECT_ALL_ACCESS` (`COMPOSITIONOBJECT_READ | COMPOSITIONOBJECT_WRITE`).
const COMPOSITIONOBJECT_ALL_ACCESS: u32 = (COMPOSITIONOBJECT_READ | COMPOSITIONOBJECT_WRITE) as u32;

/// Outcome of acquiring a target image from a Windows flip-model presenter.
pub(crate) enum WinAcquire {
    Ready(WinAcquiredImage),
    Timeout,
    Lost,
}

/// An acquired Windows-backed Vulkan image ready to render into.
pub(crate) struct WinAcquiredImage {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub extent: vk::Extent2D,
    pub format: vk::Format,
    pub readable: bool,
    pub generation: u32,
    pub index: u32,
    /// Optional GPU-side timeline semaphore wait before Vulkan writes to `image`
    /// (used by `WinDxgi` so Vulkan waits for the previous frame's D3D11 `CopyResource`).
    pub wait_timeline: Option<(vk::Semaphore, u64)>,
}

/// Outcome of presenting a frame through a Windows flip-model presenter.
pub(crate) enum WinPresentResult {
    Presented,
    Lost,
}

/// RAII wrapper for a Win32 `HANDLE` closed via `CloseHandle`.
struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: owned Win32 kernel handle.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Dynamically loaded `dcomp.dll` entry points so Windows 10 (which lacks
/// `CreatePresentationFactory`) starts up without a missing DLL import.
struct DcompDll {
    module: HMODULE,
    create_presentation_factory:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    create_device2:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    create_surface_handle: unsafe extern "system" fn(u32, *const c_void, *mut HANDLE) -> HRESULT,
}

impl DcompDll {
    fn load() -> Result<Self, String> {
        const DCOMP_DLL: [u16; 10] = [
            b'd' as u16,
            b'c' as u16,
            b'o' as u16,
            b'm' as u16,
            b'p' as u16,
            b'.' as u16,
            b'd' as u16,
            b'l' as u16,
            b'l' as u16,
            0,
        ];
        // SAFETY: loads `dcomp.dll` strictly from System32.
        let module = unsafe {
            LoadLibraryExW(
                PCWSTR::from_raw(DCOMP_DLL.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map_err(|e| format!("LoadLibraryExW(dcomp.dll): {e}"))?;

        let lookup = |name: &std::ffi::CStr| -> Result<*const c_void, String> {
            // SAFETY: `module` is a live module handle; `name` is NUL-terminated ASCII.
            let p = unsafe { GetProcAddress(module, PCSTR::from_raw(name.as_ptr().cast())) };
            p.map(|f| f as *const c_void)
                .ok_or_else(|| format!("dcomp.dll lacks {}", name.to_string_lossy()))
        };

        let pf = match lookup(c"CreatePresentationFactory") {
            Ok(p) => p,
            Err(e) => {
                // SAFETY: releasing the module loaded above on error.
                let _ = unsafe { FreeLibrary(module) };
                return Err(e);
            }
        };
        let dev2 = match lookup(c"DCompositionCreateDevice2") {
            Ok(p) => p,
            Err(e) => {
                // SAFETY: releasing the module loaded above on error.
                let _ = unsafe { FreeLibrary(module) };
                return Err(e);
            }
        };
        let sh = match lookup(c"DCompositionCreateSurfaceHandle") {
            Ok(p) => p,
            Err(e) => {
                // SAFETY: releasing the module loaded above on error.
                let _ = unsafe { FreeLibrary(module) };
                return Err(e);
            }
        };

        // SAFETY: each symbol signature matches Microsoft's `presentation.h` / `dcomp.h`
        // ABI (verified against `windows` 0.62.2).
        unsafe {
            Ok(DcompDll {
                module,
                create_presentation_factory: std::mem::transmute::<
                    *const c_void,
                    unsafe extern "system" fn(
                        *mut c_void,
                        *const GUID,
                        *mut *mut c_void,
                    ) -> HRESULT,
                >(pf),
                create_device2: std::mem::transmute::<
                    *const c_void,
                    unsafe extern "system" fn(
                        *mut c_void,
                        *const GUID,
                        *mut *mut c_void,
                    ) -> HRESULT,
                >(dev2),
                create_surface_handle: std::mem::transmute::<
                    *const c_void,
                    unsafe extern "system" fn(u32, *const c_void, *mut HANDLE) -> HRESULT,
                >(sh),
            })
        }
    }
}

impl Drop for DcompDll {
    fn drop(&mut self) {
        if !self.module.is_invalid() {
            // SAFETY: `DcompDll` is declared last in `WinComposition` so every DirectComposition
            // and Presentation COM interface is released before unloading `dcomp.dll`.
            let _ = unsafe { FreeLibrary(self.module) };
        }
    }
}

/// A shared `ID3D11Texture2D` imported into Vulkan as a `VkImage` + `VkImageView`.
/// Destroys its Vulkan handles on `Drop`; callers must wait for Vulkan work referencing it
/// to finish before dropping.
struct SharedImage {
    gpu: Arc<Gpu>,
    d3d_texture: ID3D11Texture2D,
    vk_image: vk::Image,
    vk_memory: vk::DeviceMemory,
    vk_view: vk::ImageView,
    readable: bool,
    last_vk_frame: u64,
}

impl SharedImage {
    fn create(
        gpu: Arc<Gpu>,
        d3d_device: &ID3D11Device,
        width: u32,
        height: u32,
        want_readable: bool,
    ) -> Result<Self, String> {
        let ext_mem = gpu
            .external_memory_win32_fn
            .as_ref()
            .ok_or_else(|| "VK_KHR_external_memory_win32 not loaded".to_owned())?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                as u32,
        };
        let mut texture: Option<ID3D11Texture2D> = None;
        // SAFETY: valid D3D11 device and texture description.
        unsafe { d3d_device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(|e| format!("ID3D11Device::CreateTexture2D: {e}"))?;
        let d3d_texture = texture.ok_or_else(|| "CreateTexture2D returned null".to_owned())?;
        let dxgi_res: IDXGIResource1 = d3d_texture
            .cast()
            .map_err(|e| format!("QueryInterface(IDXGIResource1): {e}"))?;
        let access = DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0;
        // SAFETY: `d3d_texture` was created with `SHARED | SHARED_NTHANDLE`.
        let nt_handle = OwnedHandle(
            unsafe { dxgi_res.CreateSharedHandle(None, access, PCWSTR::null()) }
                .map_err(|e| format!("IDXGIResource1::CreateSharedHandle: {e}"))?,
        );

        let readable = want_readable && supports_d3d11_transfer_src(&gpu);
        let usage = if readable {
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC
        } else {
            vk::ImageUsageFlags::COLOR_ATTACHMENT
        };
        let mut ext_img_info = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::D3D11_TEXTURE);
        let img_info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::B8G8R8A8_UNORM)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push(&mut ext_img_info);

        // SAFETY: live Vulkan device with `VK_KHR_external_memory_win32` enabled.
        let vk_image = unsafe { gpu.device.create_image(&img_info, None) }
            .map_err(|e| format!("vkCreateImage(external D3D11): {e}"))?;

        let import_res = (|| -> Result<(vk::DeviceMemory, vk::ImageView), String> {
            // SAFETY: `vk_image` is live.
            let mem_reqs = unsafe { gpu.device.get_image_memory_requirements(vk_image) };
            let mut handle_props = vk::MemoryWin32HandlePropertiesKHR::default();
            // SAFETY: `nt_handle` is a valid D3D11 NT texture handle.
            unsafe {
                ext_mem.get_memory_win32_handle_properties(
                    vk::ExternalMemoryHandleTypeFlags::D3D11_TEXTURE,
                    nt_handle.raw().0 as vk::HANDLE,
                    &mut handle_props,
                )
            }
            .map_err(|e| format!("vkGetMemoryWin32HandlePropertiesKHR: {e}"))?;

            let type_bits = mem_reqs.memory_type_bits & handle_props.memory_type_bits;
            let (ranked, count) =
                ranked_types(&gpu.memory_properties, type_bits, MemoryUse::GpuOnly);
            if count == 0 {
                return Err(format!(
                    "no compatible Vulkan memory type for imported D3D11 texture (bits={type_bits:#x})"
                ));
            }

            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(vk_image);
            let mut import_info = vk::ImportMemoryWin32HandleInfoKHR::default()
                .handle_type(vk::ExternalMemoryHandleTypeFlags::D3D11_TEXTURE)
                .handle(nt_handle.raw().0 as vk::HANDLE);
            let mut allocated = None;
            let mut last_err = vk::Result::ERROR_OUT_OF_DEVICE_MEMORY;
            for &mem_type in &ranked[..count] {
                let alloc_info = vk::MemoryAllocateInfo::default()
                    .allocation_size(mem_reqs.size)
                    .memory_type_index(mem_type)
                    .push(&mut dedicated)
                    .push(&mut import_info);
                // SAFETY: `nt_handle` stays valid for this call; importing D3D11_TEXTURE
                // duplicates the kernel reference and does not take handle ownership.
                match unsafe { gpu.device.allocate_memory(&alloc_info, None) } {
                    Ok(mem) => {
                        allocated = Some(mem);
                        break;
                    }
                    Err(e) => last_err = e,
                }
            }
            let vk_memory =
                allocated.ok_or_else(|| format!("vkAllocateMemory(import D3D11): {last_err}"))?;

            // SAFETY: `vk_memory` is dedicated to `vk_image`.
            if let Err(e) = unsafe { gpu.device.bind_image_memory(vk_image, vk_memory, 0) } {
                unsafe { gpu.device.free_memory(vk_memory, None) };
                return Err(format!("vkBindImageMemory(import D3D11): {e}"));
            }

            let view_info = vk::ImageViewCreateInfo::default()
                .image(vk_image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(vk::Format::B8G8R8A8_UNORM)
                .subresource_range(COLOR_RANGE);
            // SAFETY: `vk_image` is bound to `vk_memory`.
            let vk_view = match unsafe { gpu.device.create_image_view(&view_info, None) } {
                Ok(v) => v,
                Err(e) => {
                    unsafe { gpu.device.free_memory(vk_memory, None) };
                    return Err(format!("vkCreateImageView(import D3D11): {e}"));
                }
            };
            Ok((vk_memory, vk_view))
        })();

        match import_res {
            Ok((vk_memory, vk_view)) => Ok(SharedImage {
                gpu,
                d3d_texture,
                vk_image,
                vk_memory,
                vk_view,
                readable,
                last_vk_frame: 0,
            }),
            Err(e) => {
                // SAFETY: `vk_image` was created above and has no surviving views/memory.
                unsafe { gpu.device.destroy_image(vk_image, None) };
                Err(e)
            }
        }
    }
}

impl Drop for SharedImage {
    fn drop(&mut self) {
        // SAFETY: owning presenter waits for Vulkan work to complete before dropping images.
        unsafe {
            if !self.vk_view.is_null() {
                self.gpu.device.destroy_image_view(self.vk_view, None);
            }
            if !self.vk_image.is_null() {
                self.gpu.device.destroy_image(self.vk_image, None);
            }
            if !self.vk_memory.is_null() {
                self.gpu.device.free_memory(self.vk_memory, None);
            }
        }
    }
}

/// Checks whether importing `D3D11_TEXTURE` with `COLOR_ATTACHMENT | TRANSFER_SRC` is
/// supported on `gpu` (for screenshots).
fn supports_d3d11_transfer_src(gpu: &Gpu) -> bool {
    let mut ext_img_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::D3D11_TEXTURE);
    let img_info = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(vk::Format::B8G8R8A8_UNORM)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC)
        .push(&mut ext_img_info);
    let mut ext_img_props = vk::ExternalImageFormatProperties::default();
    let mut img_props = vk::ImageFormatProperties2::default().push(&mut ext_img_props);
    // SAFETY: Vulkan 1.2 core query on a live physical device.
    unsafe {
        gpu.instance
            .raw
            .get_physical_device_image_format_properties2(gpu.physical, &img_info, &mut img_props)
    }
    .is_ok()
        && ext_img_props
            .external_memory_properties
            .external_memory_features
            .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
}

/// A shared `ID3D11Fence` paired with its imported Vulkan timeline semaphore.
/// Destroys the Vulkan semaphore on `Drop`; callers must wait for Vulkan idle first.
struct SharedFence {
    gpu: Arc<Gpu>,
    d3d_fence: ID3D11Fence,
    vk_semaphore: vk::Semaphore,
}

impl SharedFence {
    fn create(gpu: Arc<Gpu>, d3d_device5: &ID3D11Device5) -> Result<Self, String> {
        let ext_sem = gpu
            .external_semaphore_win32_fn
            .as_ref()
            .ok_or_else(|| "VK_KHR_external_semaphore_win32 not loaded".to_owned())?;
        let mut fence: Option<ID3D11Fence> = None;
        // SAFETY: live `ID3D11Device5`.
        unsafe { d3d_device5.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence) }
            .map_err(|e| format!("ID3D11Device5::CreateFence: {e}"))?;
        let d3d_fence = fence.ok_or_else(|| "CreateFence returned null".to_owned())?;
        // SAFETY: `d3d_fence` was created with `D3D11_FENCE_FLAG_SHARED`.
        let nt_handle = OwnedHandle(
            unsafe { d3d_fence.CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR::null()) }
                .map_err(|e| format!("ID3D11Fence::CreateSharedHandle: {e}"))?,
        );

        let mut type_info = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let sem_info = vk::SemaphoreCreateInfo::default().push(&mut type_info);
        // SAFETY: plain timeline semaphore creation.
        let vk_semaphore = unsafe { gpu.device.create_semaphore(&sem_info, None) }
            .map_err(|e| format!("vkCreateSemaphore(shared timeline): {e}"))?;

        let import_info = vk::ImportSemaphoreWin32HandleInfoKHR::default()
            .semaphore(vk_semaphore)
            .flags(vk::SemaphoreImportFlags::empty())
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::D3D12_FENCE)
            .handle(nt_handle.raw().0 as vk::HANDLE);
        // SAFETY: `vk_semaphore` is a live timeline semaphore and `nt_handle` is a valid
        // shared D3D11/D3D12 fence NT handle; Vulkan duplicates the reference.
        if let Err(e) = unsafe { ext_sem.import_semaphore_win32_handle(&import_info) } {
            unsafe { gpu.device.destroy_semaphore(vk_semaphore, None) };
            return Err(format!("vkImportSemaphoreWin32HandleKHR: {e}"));
        }

        Ok(SharedFence {
            gpu,
            d3d_fence,
            vk_semaphore,
        })
    }
}

impl Drop for SharedFence {
    fn drop(&mut self) {
        if !self.vk_semaphore.is_null() {
            // SAFETY: owning presenter waits for Vulkan idle before dropping fences.
            unsafe { self.gpu.device.destroy_semaphore(self.vk_semaphore, None) };
        }
    }
}

/// D3D11 + DXGI device matched by LUID to the chosen Vulkan physical device.
struct D3d11Core {
    factory: IDXGIFactory4,
    device: ID3D11Device,
    device5: ID3D11Device5,
    context: ID3D11DeviceContext,
    context4: ID3D11DeviceContext4,
    tearing_supported: bool,
}

impl D3d11Core {
    /// `threading`: how the device may be used from threads, its own or the driver's.
    fn create(
        luid_bytes: [u8; vk::LUID_SIZE],
        threading: D3D11_CREATE_DEVICE_FLAG,
    ) -> Result<Self, String> {
        let luid = LUID {
            LowPart: u32::from_le_bytes([
                luid_bytes[0],
                luid_bytes[1],
                luid_bytes[2],
                luid_bytes[3],
            ]),
            HighPart: i32::from_le_bytes([
                luid_bytes[4],
                luid_bytes[5],
                luid_bytes[6],
                luid_bytes[7],
            ]),
        };
        // SAFETY: standard DXGI factory creation.
        let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
            .map_err(|e| format!("CreateDXGIFactory2: {e}"))?;
        // SAFETY: live factory and valid adapter LUID from Vulkan.
        let adapter: IDXGIAdapter1 = unsafe { factory.EnumAdapterByLuid(luid) }
            .map_err(|e| format!("IDXGIFactory4::EnumAdapterByLuid: {e}"))?;

        let tearing_supported = factory.cast::<IDXGIFactory5>().ok().is_some_and(|f5| {
            let mut allow = 0u32;
            // SAFETY: `allow` is a 4-byte `BOOL` as required by `ALLOW_TEARING`.
            unsafe {
                f5.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    (&mut allow as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                )
            }
            .is_ok()
                && allow != 0
        });

        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: creating a D3D11 device on the matched DXGI adapter
        // (`D3D_DRIVER_TYPE_UNKNOWN` is required when passing a non-null adapter); the
        // callers keep to what they pass as `threading`.
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | threading,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(|e| format!("D3D11CreateDevice: {e}"))?;

        let device = device.ok_or_else(|| "D3D11CreateDevice returned null device".to_owned())?;
        let context =
            context.ok_or_else(|| "D3D11CreateDevice returned null context".to_owned())?;
        let device5: ID3D11Device5 = device
            .cast()
            .map_err(|e| format!("QueryInterface(ID3D11Device5): {e}"))?;
        let context4: ID3D11DeviceContext4 = context
            .cast()
            .map_err(|e| format!("QueryInterface(ID3D11DeviceContext4): {e}"))?;

        Ok(D3d11Core {
            factory,
            device,
            device5,
            context,
            context4,
            tearing_supported,
        })
    }
}

/// One registered presentation buffer in `WinComposition`.
struct CompSlot {
    shared: SharedImage,
    presentation_buffer: IPresentationBuffer,
    available_event: OwnedHandle,
}

/// Windows 11 zero-copy presentation via `IPresentationManager` + DirectComposition.
struct WinComposition {
    gpu: Arc<Gpu>,
    d3d: D3d11Core,
    render_fence: SharedFence,
    render_seq: u64,
    // Keep DirectComposition + Presentation objects ahead of `_dcomp_dll` so all COM
    // interfaces are released before `FreeLibrary(dcomp.dll)`.
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual2,
    _dcomp_surface: IUnknown,
    _dcomp_device: IDCompositionDesktopDevice,
    _surface_handle: OwnedHandle,
    _factory: IPresentationFactory,
    manager: IPresentationManager,
    surface: IPresentationSurface,
    retiring_fence: ID3D11Fence,
    retire_event: OwnedHandle,
    lost_event: OwnedHandle,
    buffers: Vec<CompSlot>,
    next_slot: usize,
    extent: vk::Extent2D,
    generation: u32,
    last_present_id: u64,
    known_retired: u64,
    display_timing: Option<DisplayTiming>,
    last_displayed_ns: Option<u64>,
    independent_flip_supported: bool,
    // MUST remain the last field so `dcomp.dll` is unloaded only after every COM release.
    _dcomp_dll: DcompDll,
}

impl WinComposition {
    fn create(
        gpu: Arc<Gpu>,
        luid: [u8; vk::LUID_SIZE],
        hwnd: HWND,
        pixel_size: (u32, u32),
        want_readable: bool,
        generation: u32,
    ) -> Result<Self, String> {
        let dcomp_dll = DcompDll::load()?;
        let d3d = D3d11Core::create(luid, D3D11_CREATE_DEVICE_SINGLETHREADED)?;
        let render_fence = SharedFence::create(gpu.clone(), &d3d.device5)?;

        let mut factory_raw = ptr::null_mut();
        // SAFETY: `d3d.device` is a live `ID3D11Device` (`IUnknown`); `create_presentation_factory`
        // came from `dcomp.dll`.
        let hr = unsafe {
            (dcomp_dll.create_presentation_factory)(
                d3d.device.as_raw(),
                &IPresentationFactory::IID,
                &mut factory_raw,
            )
        };
        if hr.is_err() || factory_raw.is_null() {
            return Err(format!("CreatePresentationFactory: {hr:?}"));
        }
        // SAFETY: `CreatePresentationFactory` returned a live `IPresentationFactory`.
        let factory: IPresentationFactory = unsafe { IPresentationFactory::from_raw(factory_raw) };

        // SAFETY: live `IPresentationFactory`.
        let supported = unsafe { factory.IsPresentationSupported() } != 0;
        if !supported {
            return Err("IPresentationFactory::IsPresentationSupported returned false".to_owned());
        }
        // SAFETY: live `IPresentationFactory`.
        let independent_flip_supported =
            unsafe { factory.IsPresentationSupportedWithIndependentFlip() } != 0;

        // SAFETY: live `IPresentationFactory`.
        let manager = unsafe { factory.CreatePresentationManager() }
            .map_err(|e| format!("CreatePresentationManager: {e}"))?;
        // SAFETY: live `IPresentationManager`.
        let retiring_fence: ID3D11Fence = unsafe { manager.GetPresentRetiringFence() }
            .map_err(|e| format!("GetPresentRetiringFence: {e}"))?;
        // SAFETY: live `IPresentationManager`.
        let lost_event = OwnedHandle(
            unsafe { manager.GetLostEvent() }.map_err(|e| format!("GetLostEvent: {e}"))?,
        );
        // Best-effort enable independent-flip statistics for display timing feedback.
        // SAFETY: live `IPresentationManager`.
        let _ = unsafe {
            manager.EnablePresentStatisticsKind(PresentStatisticsKind_IndependentFlipFrame, 1)
        };

        // SAFETY: creating an auto-reset event for `retiring_fence.SetEventOnCompletion`.
        let retire_event = OwnedHandle(
            unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
                .map_err(|e| format!("CreateEventW(retire): {e}"))?,
        );

        let mut surface_handle_raw = HANDLE::default();
        // SAFETY: `create_surface_handle` came from `dcomp.dll`.
        let hr = unsafe {
            (dcomp_dll.create_surface_handle)(
                COMPOSITIONOBJECT_ALL_ACCESS,
                ptr::null(),
                &mut surface_handle_raw,
            )
        };
        if hr.is_err() || surface_handle_raw.is_invalid() {
            return Err(format!("DCompositionCreateSurfaceHandle: {hr:?}"));
        }
        let surface_handle = OwnedHandle(surface_handle_raw);

        // SAFETY: `surface_handle` is a live composition surface handle.
        let surface = unsafe { manager.CreatePresentationSurface(surface_handle.raw()) }
            .map_err(|e| format!("CreatePresentationSurface: {e}"))?;

        let dxgi_device: IDXGIDevice = d3d
            .device
            .cast()
            .map_err(|e| format!("QueryInterface(IDXGIDevice): {e}"))?;
        let mut dcomp_raw = ptr::null_mut();
        // SAFETY: `dxgi_device` is a live `IDXGIDevice`; `create_device2` came from `dcomp.dll`.
        let hr = unsafe {
            (dcomp_dll.create_device2)(
                dxgi_device.as_raw(),
                &IDCompositionDesktopDevice::IID,
                &mut dcomp_raw,
            )
        };
        if hr.is_err() || dcomp_raw.is_null() {
            return Err(format!("DCompositionCreateDevice2: {hr:?}"));
        }
        // SAFETY: `DCompositionCreateDevice2` returned a live `IDCompositionDesktopDevice`.
        let dcomp_device: IDCompositionDesktopDevice =
            unsafe { IDCompositionDesktopDevice::from_raw(dcomp_raw) };

        // SAFETY: `hwnd` is the live window owned by the caller for the lifetime of FrameLoop.
        let dcomp_target = unsafe { dcomp_device.CreateTargetForHwnd(hwnd, false) }
            .map_err(|e| format!("CreateTargetForHwnd: {e}"))?;
        // SAFETY: live DirectComposition desktop device.
        let dcomp_visual =
            unsafe { dcomp_device.CreateVisual() }.map_err(|e| format!("CreateVisual: {e}"))?;
        // SAFETY: `surface_handle` is a live composition surface handle.
        let dcomp_surface = unsafe { dcomp_device.CreateSurfaceFromHandle(surface_handle.raw()) }
            .map_err(|e| format!("CreateSurfaceFromHandle: {e}"))?;
        // SAFETY: wiring visual tree root -> visual -> composition surface and committing.
        unsafe {
            dcomp_visual
                .SetContent(&dcomp_surface)
                .map_err(|e| format!("SetContent: {e}"))?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .map_err(|e| format!("SetRoot: {e}"))?;
            dcomp_device.Commit().map_err(|e| format!("Commit: {e}"))?;
        }

        let mut comp = WinComposition {
            gpu,
            d3d,
            render_fence,
            render_seq: 0,
            _dcomp_target: dcomp_target,
            _dcomp_visual: dcomp_visual,
            _dcomp_surface: dcomp_surface,
            _dcomp_device: dcomp_device,
            _surface_handle: surface_handle,
            _factory: factory,
            manager,
            surface,
            retiring_fence,
            retire_event,
            lost_event,
            buffers: Vec::with_capacity(COMP_BUFFER_COUNT),
            next_slot: 0,
            extent: vk::Extent2D {
                width: pixel_size.0,
                height: pixel_size.1,
            },
            generation,
            last_present_id: 0,
            known_retired: 0,
            display_timing: None,
            last_displayed_ns: None,
            independent_flip_supported,
            _dcomp_dll: dcomp_dll,
        };
        comp.allocate_buffers(pixel_size, want_readable, generation)?;
        Ok(comp)
    }

    fn allocate_buffers(
        &mut self,
        pixel_size: (u32, u32),
        want_readable: bool,
        generation: u32,
    ) -> Result<(), String> {
        let (w, h) = pixel_size;
        let mut new_buffers = Vec::with_capacity(COMP_BUFFER_COUNT);
        for _ in 0..COMP_BUFFER_COUNT {
            let shared =
                SharedImage::create(self.gpu.clone(), &self.d3d.device, w, h, want_readable)?;
            // SAFETY: `shared.d3d_texture` is a live `ID3D11Texture2D` created on `self.d3d.device`.
            let presentation_buffer =
                unsafe { self.manager.AddBufferFromResource(&shared.d3d_texture) }
                    .map_err(|e| format!("IPresentationManager::AddBufferFromResource: {e}"))?;
            // SAFETY: live `IPresentationBuffer`.
            let available_event = OwnedHandle(
                unsafe { presentation_buffer.GetAvailableEvent() }
                    .map_err(|e| format!("IPresentationBuffer::GetAvailableEvent: {e}"))?,
            );
            new_buffers.push(CompSlot {
                shared,
                presentation_buffer,
                available_event,
            });
        }

        let rect = RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        // SAFETY: configuring opaque (`ALPHA_MODE_IGNORE`) sRGB surface and source rect
        // matching the buffer size (required for DWM Independent Flip promotion).
        unsafe {
            self.surface
                .SetAlphaMode(DXGI_ALPHA_MODE_IGNORE)
                .map_err(|e| format!("IPresentationSurface::SetAlphaMode: {e}"))?;
            self.surface
                .SetColorSpace(DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709)
                .map_err(|e| format!("IPresentationSurface::SetColorSpace: {e}"))?;
            self.surface
                .SetSourceRect(&rect)
                .map_err(|e| format!("IPresentationSurface::SetSourceRect: {e}"))?;
        }

        // Caller already waited for prior Vulkan work to complete before resize.
        self.buffers = new_buffers;
        self.next_slot = 0;
        self.extent = vk::Extent2D {
            width: w,
            height: h,
        };
        self.generation = generation;
        Ok(())
    }

    fn is_lost(&self) -> bool {
        // SAFETY: `lost_event` is a live kernel event from `IPresentationManager::GetLostEvent`.
        unsafe { WaitForSingleObject(self.lost_event.raw(), 0) == WAIT_OBJECT_0 }
    }

    fn acquire(&mut self, completed_vk_frame: u64, timeout: Duration) -> WinAcquire {
        if self.is_lost() {
            return WinAcquire::Lost;
        }
        let n = self.buffers.len();
        if n == 0 {
            return WinAcquire::Lost;
        }
        // Fast path: check for an already-available buffer whose last Vulkan render finished.
        for offset in 0..n {
            let i = (self.next_slot + offset) % n;
            let slot = &self.buffers[i];
            if slot.shared.last_vk_frame <= completed_vk_frame {
                // SAFETY: live `IPresentationBuffer`.
                let avail = unsafe { slot.presentation_buffer.IsAvailable() }.unwrap_or(0) != 0;
                if avail {
                    self.next_slot = (i + 1) % n;
                    return WinAcquire::Ready(WinAcquiredImage {
                        image: slot.shared.vk_image,
                        view: slot.shared.vk_view,
                        extent: self.extent,
                        format: vk::Format::B8G8R8A8_UNORM,
                        readable: slot.shared.readable,
                        generation: self.generation,
                        index: i as u32,
                        wait_timeline: None,
                    });
                }
            }
        }
        // Slow path: wait until any Vulkan-idle buffer becomes available or manager is lost.
        let mut handles = [HANDLE::default(); COMP_BUFFER_COUNT + 1];
        let mut indices = [0usize; COMP_BUFFER_COUNT];
        let mut count = 0usize;
        for offset in 0..n {
            let i = (self.next_slot + offset) % n;
            if self.buffers[i].shared.last_vk_frame <= completed_vk_frame {
                handles[count] = self.buffers[i].available_event.raw();
                indices[count] = i;
                count += 1;
            }
        }
        if count == 0 {
            return WinAcquire::Timeout;
        }
        let lost_idx = count;
        handles[lost_idx] = self.lost_event.raw();
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: every handle in `handles[..=lost_idx]` is a live Win32 event handle.
        let wait = unsafe { WaitForMultipleObjects(&handles[..=lost_idx], false, ms) };
        if wait == WAIT_TIMEOUT {
            return WinAcquire::Timeout;
        }
        if let Some(which) = wait.0.checked_sub(WAIT_OBJECT_0.0).map(|w| w as usize) {
            if which == lost_idx {
                return WinAcquire::Lost;
            }
            if which < count {
                let i = indices[which];
                self.next_slot = (i + 1) % n;
                let slot = &self.buffers[i];
                return WinAcquire::Ready(WinAcquiredImage {
                    image: slot.shared.vk_image,
                    view: slot.shared.vk_view,
                    extent: self.extent,
                    format: vk::Format::B8G8R8A8_UNORM,
                    readable: slot.shared.readable,
                    generation: self.generation,
                    index: i as u32,
                    wait_timeline: None,
                });
            }
        }
        WinAcquire::Timeout
    }

    fn present(&mut self, index: u32, vk_frame: u64, render_seq: u64) -> WinPresentResult {
        let Some(slot) = self.buffers.get_mut(index as usize) else {
            return WinPresentResult::Lost;
        };
        slot.shared.last_vk_frame = vk_frame;
        // SAFETY: Vulkan's `vkQueueSubmit2` has already queued the signal of
        // `render_fence` to `render_seq`. Queue a GPU-side wait on D3D11, bind the buffer,
        // flush so the wait enters WDDM, and present to DWM.
        unsafe {
            if let Err(e) = self
                .d3d
                .context4
                .Wait(&self.render_fence.d3d_fence, render_seq)
            {
                eprintln!("[gpu] ID3D11DeviceContext4::Wait failed: {e}");
                return WinPresentResult::Lost;
            }
            if let Err(e) = self.surface.SetBuffer(&slot.presentation_buffer) {
                eprintln!("[gpu] IPresentationSurface::SetBuffer failed: {e}");
                return WinPresentResult::Lost;
            }
            self.d3d.context.Flush();
            let id = self.manager.GetNextPresentId();
            match self.manager.Present() {
                Ok(()) => {
                    self.last_present_id = id;
                    WinPresentResult::Presented
                }
                Err(e) if e.code() == PRESENTATION_ERROR_LOST => WinPresentResult::Lost,
                Err(e) => {
                    eprintln!("[gpu] IPresentationManager::Present failed: {e}");
                    WinPresentResult::Lost
                }
            }
        }
    }

    fn wait_for_present(&mut self, frames_ahead: u64, timeout: Duration) {
        let target_id = self.last_present_id.saturating_sub(frames_ahead + 1);
        if target_id == 0 || target_id <= self.known_retired {
            return;
        }
        // SAFETY: live `ID3D11Fence` from `GetPresentRetiringFence`.
        let completed = unsafe { self.retiring_fence.GetCompletedValue() };
        if completed >= target_id {
            self.known_retired = completed;
            return;
        }
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: `retire_event` is an owned auto-reset event.
        unsafe {
            let _ = ResetEvent(self.retire_event.raw());
            if self
                .retiring_fence
                .SetEventOnCompletion(target_id, self.retire_event.raw())
                .is_ok()
            {
                let _ = WaitForSingleObject(self.retire_event.raw(), ms);
            }
            self.known_retired = self.retiring_fence.GetCompletedValue();
        }
    }

    fn drain_present_timing(
        &mut self,
        policy: PresentPolicy,
        vrr_cap_active: bool,
        intervals: &mut [u64; 8],
        interval_count: &mut usize,
        samples: &mut u64,
        missed_refreshes: &mut u64,
    ) {
        const MAX_PLAUSIBLE_NS: u64 = 10_000_000_000;
        for _ in 0..16 {
            // SAFETY: live `IPresentationManager`.
            let Ok(stat) = (unsafe { self.manager.GetNextPresentStatistics() }) else {
                break;
            };
            // SAFETY: live `IPresentStatistics`.
            if unsafe { stat.GetKind() } != PresentStatisticsKind_IndependentFlipFrame {
                continue;
            }
            let Ok(iflip) = stat.cast::<IIndependentFlipFramePresentStatistics>() else {
                continue;
            };
            // SAFETY: `SystemInterruptTime` is in 100 ns ticks.
            let displayed_ns = unsafe { iflip.GetDisplayedTime() }
                .value
                .saturating_mul(100);
            let duration_ns = unsafe { iflip.GetPresentDuration() }
                .value
                .saturating_mul(100);
            *samples += 1;
            if duration_ns > 0 {
                self.display_timing = Some(DisplayTiming::from_raw(duration_ns, duration_ns));
            }
            if displayed_ns > 0 {
                if let Some(prev) = self.last_displayed_ns
                    && displayed_ns > prev
                {
                    let delta = displayed_ns - prev;
                    if delta <= MAX_PLAUSIBLE_NS {
                        if *interval_count < intervals.len() {
                            intervals[*interval_count] = delta;
                            *interval_count += 1;
                        }
                        if policy == PresentPolicy::VSync
                            && !vrr_cap_active
                            && let Some(dt) = self.display_timing
                            && !dt.vrr
                            && dt.refresh_duration_ns > 0
                        {
                            *missed_refreshes +=
                                crate::frame::missed_refresh_count(delta, dt.refresh_duration_ns);
                        }
                    }
                }
                self.last_displayed_ns = Some(displayed_ns);
            }
        }
    }
}

impl Drop for WinComposition {
    fn drop(&mut self) {
        // SAFETY: wait for Vulkan idle before fields (`buffers`, `render_fence`, COM
        // interfaces, and finally `_dcomp_dll`) drop in declaration order.
        unsafe {
            let _ = self.gpu.device.device_wait_idle();
        }
    }
}

/// One shared staging texture in `WinDxgi` paired with the `copy_done_fence` sequence of
/// its most recent D3D11 `CopyResource`.
struct DxgiSlot {
    shared: SharedImage,
    copy_seq: u64,
}

/// What a [`FlipThread`] owns of its presenter's COM objects.
struct FlipTarget {
    context: ID3D11DeviceContext,
    context4: ID3D11DeviceContext4,
    render_fence: ID3D11Fence,
    copy_done_fence: ID3D11Fence,
    swapchain: IDXGISwapChain3,
}

// SAFETY: the device is created without `D3D11_CREATE_DEVICE_SINGLETHREADED`, so these
// free-threaded objects may move between threads. The immediate context allows one thread
// at a time: the presenter uses it only after `FlipThread::drain`.
unsafe impl Send for FlipTarget {}

/// One rendered frame on its way to the screen.
struct FlipJob {
    source: ID3D11Texture2D,
    backbuffer: ID3D11Texture2D,
    render_seq: u64,
    copy_seq: u64,
    sync_interval: u32,
    flags: DXGI_PRESENT,
}

// SAFETY: as for `FlipTarget`.
unsafe impl Send for FlipJob {}

#[derive(Default)]
struct FlipQueue {
    jobs: VecDeque<FlipJob>,
    /// A job is taken and not finished.
    busy: bool,
    /// The last `copy_seq` whose copy is on its way to the GPU.
    issued: u64,
    lost: bool,
    quit: bool,
}

#[derive(Default)]
struct FlipShared {
    queue: Mutex<FlipQueue>,
    changed: Condvar,
}

impl FlipShared {
    fn lock(&self) -> MutexGuard<'_, FlipQueue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits while `blocked` holds.
    fn wait_while(&self, blocked: impl FnMut(&mut FlipQueue) -> bool) -> MutexGuard<'_, FlipQueue> {
        self.changed
            .wait_while(self.lock(), blocked)
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The thread that copies and flips [`WinDxgi`]'s frames, in the order they came.
///
/// Those D3D11 calls can block: on Intel's driver, for 10 to 30 ms several times a minute
/// inside `Signal` (it seems to wait for a thread of its own), and without that thread for
/// about one frame in ten inside `Present` (UHD 770, 2026-12-30). Here neither holds up the
/// next frame's input, recording or submit.
struct FlipThread {
    shared: Arc<FlipShared>,
    thread: Option<JoinHandle<()>>,
}

impl FlipThread {
    fn start(target: FlipTarget) -> Result<Self, String> {
        let shared = Arc::new(FlipShared::default());
        let of_thread = shared.clone();
        let thread = std::thread::Builder::new()
            .name("flip".to_owned())
            .spawn(move || run_flips(&target, &of_thread))
            .map_err(|e| format!("starting the flip thread: {e}"))?;
        Ok(FlipThread {
            shared,
            thread: Some(thread),
        })
    }

    /// Hands a frame over; false once the device is lost.
    fn push(&self, job: FlipJob) -> bool {
        let mut queue = self.shared.lock();
        if queue.lost {
            return false;
        }
        queue.jobs.push_back(job);
        drop(queue);
        self.shared.changed.notify_all();
        true
    }

    /// Waits until the copy `copy_seq` is on its way to the GPU, so that a semaphore wait
    /// for it is sure to end; false once the device is lost.
    fn wait_issued(&self, copy_seq: u64) -> bool {
        !self
            .shared
            .wait_while(|q| !q.lost && q.issued < copy_seq)
            .lost
    }

    /// Waits until no frame is queued or being flipped: from then until the next `push` the
    /// caller may use the immediate context.
    fn drain(&self) {
        drop(self.shared.wait_while(|q| q.busy || !q.jobs.is_empty()));
    }
}

impl FlipThread {
    /// Ends the thread once its frames are out, and with it its references to the swapchain
    /// and the device.
    fn stop(&mut self) {
        self.shared.lock().quit = true;
        self.shared.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for FlipThread {
    fn drop(&mut self) {
        self.stop();
    }
}

/// [`FlipThread`]'s loop: ends once asked to and out of jobs.
fn run_flips(target: &FlipTarget, shared: &FlipShared) {
    loop {
        let mut queue = shared.wait_while(|q| q.jobs.is_empty() && !q.quit);
        let Some(job) = queue.jobs.pop_front() else {
            return;
        };
        queue.busy = true;
        let lost = queue.lost;
        drop(queue);
        let copy_seq = job.copy_seq;
        let flipped = !lost && flip(target, &job);
        // Its backbuffer reference goes before anyone waiting for `drain` goes on: DXGI
        // resizes only without any.
        drop(job);
        let mut queue = shared.lock();
        queue.busy = false;
        queue.issued = copy_seq;
        queue.lost |= !flipped;
        drop(queue);
        shared.changed.notify_all();
    }
}

/// Copies a frame into the backbuffer once Vulkan has rendered it, and flips; false when the
/// device is lost.
fn flip(target: &FlipTarget, job: &FlipJob) -> bool {
    // SAFETY: GPU-side wait for Vulkan's `render_fence`, GPU-side `CopyResource` into the
    // current DXGI backbuffer, GPU-side signal of `copy_done_fence`, then flip
    // (`IDXGISwapChain::Present` flushes the D3D11 context automatically). Every object is
    // live, and the immediate context is this thread's until the queue is drained.
    unsafe {
        if let Err(e) = target.context4.Wait(&target.render_fence, job.render_seq) {
            eprintln!("[gpu] ID3D11DeviceContext4::Wait failed: {e}");
            return false;
        }
        target.context.CopyResource(&job.backbuffer, &job.source);
        if let Err(e) = target
            .context4
            .Signal(&target.copy_done_fence, job.copy_seq)
        {
            eprintln!("[gpu] ID3D11DeviceContext4::Signal failed: {e}");
            return false;
        }
        let hr = target.swapchain.Present(job.sync_interval, job.flags);
        if hr.is_ok() {
            if hr == DXGI_STATUS_OCCLUDED {
                // Ensure `copy_done_fence` is flushed even if `Present` short-circuits
                // while occluded so the next Vulkan frame never hangs waiting on it.
                target.context.Flush();
            }
            return true;
        }
        target.context.Flush();
        if hr != DXGI_ERROR_DEVICE_REMOVED && hr != DXGI_ERROR_DEVICE_RESET {
            eprintln!("[gpu] IDXGISwapChain::Present failed: {hr:?}");
        }
        false
    }
}

/// Windows DXGI flip-discard presenter (`IDXGISwapChain3`) for Windows 10 & 11: promotes
/// windowed, maximised, and borderless fullscreen into `Hardware Composed: Independent
/// Flip` with explicit `ALLOW_TEARING` support.
struct WinDxgi {
    gpu: Arc<Gpu>,
    render_fence: SharedFence,
    copy_done_fence: SharedFence,
    copy_done_event: OwnedHandle,
    render_seq: u64,
    copy_seq: u64,
    // Keep staging textures and cached DXGI backbuffer ahead of `swapchain` and `d3d` so
    // all backbuffer references release before `swapchain` and `d3d` drop.
    buffers: Vec<DxgiSlot>,
    backbuffer: Option<ID3D11Texture2D>,
    swapchain: IDXGISwapChain3,
    swapchain_flags: DXGI_SWAP_CHAIN_FLAG,
    waitable: OwnedHandle,
    flip: FlipThread,
    buffer_count: u32,
    next_slot: usize,
    extent: vk::Extent2D,
    generation: u32,
    latency_set_for_vsync: Option<bool>,
    just_resized: bool,
    d3d: D3d11Core,
}

impl WinDxgi {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gpu: Arc<Gpu>,
        luid: [u8; vk::LUID_SIZE],
        hwnd: HWND,
        pixel_size: (u32, u32),
        policy: PresentPolicy,
        frames_ahead: u64,
        want_readable: bool,
        generation: u32,
    ) -> Result<Self, String> {
        let d3d = D3d11Core::create(
            luid,
            D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
        )?;
        let render_fence = SharedFence::create(gpu.clone(), &d3d.device5)?;
        let copy_done_fence = SharedFence::create(gpu.clone(), &d3d.device5)?;
        // SAFETY: auto-reset event for waiting on `copy_done_fence` during resize/drop.
        let copy_done_event = OwnedHandle(
            unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
                .map_err(|e| format!("CreateEventW(dxgi_copy): {e}"))?,
        );

        let buffer_count = DXGI_BACKBUFFER_COUNT;
        let mut flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0;
        if d3d.tearing_supported {
            flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0;
        }
        let swapchain_flags = DXGI_SWAP_CHAIN_FLAG(flags);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: pixel_size.0,
            Height: pixel_size.1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: windows_core::BOOL(0),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: buffer_count,
            // `DXGI_SCALING_NONE` keeps pixels 1:1 during resize/maximise/restore animations
            // instead of stretching an older backbuffer (which visibly pops the UI larger),
            // matching SDL3's own D3D11/D3D12 flip-model swapchains.
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: flags as u32,
        };
        // SAFETY: live factory, D3D11 device, and HWND.
        let sc1: IDXGISwapChain1 = unsafe {
            d3d.factory.CreateSwapChainForHwnd(
                &d3d.device,
                hwnd,
                &desc,
                None,
                Option::<&IDXGIOutput>::None,
            )
        }
        .map_err(|e| format!("CreateSwapChainForHwnd: {e}"))?;
        // Fill any transient uncovered margin during live resize with solid black instead
        // of the default white GDI brush.
        let bg = DXGI_RGBA {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        // SAFETY: live flip-model `IDXGISwapChain1` and valid `DXGI_RGBA` pointer.
        let _ = unsafe { sc1.SetBackgroundColor(&bg) };
        // Prevent DXGI from hijacking Alt+Enter away from SDL3.
        // SAFETY: live factory and HWND.
        let _ = unsafe {
            d3d.factory
                .MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)
        };
        let swapchain: IDXGISwapChain3 = sc1
            .cast()
            .map_err(|e| format!("QueryInterface(IDXGISwapChain3): {e}"))?;
        // SAFETY: created with `FRAME_LATENCY_WAITABLE_OBJECT`.
        let waitable = OwnedHandle(unsafe { swapchain.GetFrameLatencyWaitableObject() });

        let flip = FlipThread::start(FlipTarget {
            context: d3d.context.clone(),
            context4: d3d.context4.clone(),
            render_fence: render_fence.d3d_fence.clone(),
            copy_done_fence: copy_done_fence.d3d_fence.clone(),
            swapchain: swapchain.clone(),
        })?;

        let mut dxgi = WinDxgi {
            gpu,
            render_fence,
            copy_done_fence,
            copy_done_event,
            render_seq: 0,
            copy_seq: 0,
            buffers: Vec::with_capacity(DXGI_STAGING_COUNT),
            backbuffer: None,
            swapchain,
            swapchain_flags,
            waitable,
            flip,
            buffer_count,
            next_slot: 0,
            extent: vk::Extent2D {
                width: pixel_size.0,
                height: pixel_size.1,
            },
            generation,
            latency_set_for_vsync: None,
            just_resized: true,
            d3d,
        };
        dxgi.fetch_backbuffer()?;
        dxgi.configure_latency(policy, frames_ahead);
        dxgi.allocate_staging(pixel_size, want_readable)?;
        Ok(dxgi)
    }

    fn fetch_backbuffer(&mut self) -> Result<(), String> {
        // On Direct3D 11 with `DXGI_SWAP_EFFECT_FLIP_DISCARD`, `GetBuffer(0)` is the only
        // valid index (`i > 0` returns `DXGI_ERROR_INVALID_CALL`); the D3D11 runtime rotates
        // buffer 0 to the active backbuffer automatically after every `Present`.
        // SAFETY: `swapchain` is live and created on a D3D11 device.
        let bb: ID3D11Texture2D = unsafe { self.swapchain.GetBuffer(0) }
            .map_err(|e| format!("IDXGISwapChain::GetBuffer(0): {e}"))?;
        self.backbuffer = Some(bb);
        Ok(())
    }

    fn configure_latency(&mut self, policy: PresentPolicy, frames_ahead: u64) {
        let is_vsync = policy == PresentPolicy::VSync;
        if self.latency_set_for_vsync == Some(is_vsync) {
            return;
        }
        let max_latency = if is_vsync {
            (frames_ahead as u32 + 1).clamp(1, 2)
        } else {
            self.buffer_count.saturating_sub(1).clamp(1, 2)
        };
        self.flip.drain();
        // SAFETY: created with `FRAME_LATENCY_WAITABLE_OBJECT`.
        let _ = unsafe { self.swapchain.SetMaximumFrameLatency(max_latency) };
        self.latency_set_for_vsync = Some(is_vsync);
    }

    fn allocate_staging(
        &mut self,
        pixel_size: (u32, u32),
        want_readable: bool,
    ) -> Result<(), String> {
        let (w, h) = pixel_size;
        let mut next = Vec::with_capacity(DXGI_STAGING_COUNT);
        for _ in 0..DXGI_STAGING_COUNT {
            let shared =
                SharedImage::create(self.gpu.clone(), &self.d3d.device, w, h, want_readable)?;
            next.push(DxgiSlot {
                shared,
                copy_seq: 0,
            });
        }
        self.buffers = next;
        self.next_slot = 0;
        self.extent = vk::Extent2D {
            width: w,
            height: h,
        };
        Ok(())
    }

    fn wait_copy_idle(&self) {
        self.flip.drain();
        if self.copy_seq == 0 {
            return;
        }
        // SAFETY: live `ID3D11Fence` and auto-reset event.
        unsafe {
            if self.copy_done_fence.d3d_fence.GetCompletedValue() >= self.copy_seq {
                return;
            }
            let _ = ResetEvent(self.copy_done_event.raw());
            if self
                .copy_done_fence
                .d3d_fence
                .SetEventOnCompletion(self.copy_seq, self.copy_done_event.raw())
                .is_ok()
            {
                let _ = WaitForSingleObject(self.copy_done_event.raw(), 250);
            }
        }
    }

    fn resize(
        &mut self,
        pixel_size: (u32, u32),
        policy: PresentPolicy,
        frames_ahead: u64,
        want_readable: bool,
        generation: u32,
    ) -> Result<(), String> {
        self.wait_copy_idle();
        self.buffers.clear();
        // DXGI requires every outstanding backbuffer COM reference to be released and flushed
        // from the D3D11 immediate context before `ResizeBuffers`.
        self.backbuffer = None;
        // SAFETY: live D3D11 immediate context; flushes deferred release of the old backbuffer.
        unsafe { self.d3d.context.Flush() };
        let (w, h) = pixel_size;
        // SAFETY: no outstanding COM references to DXGI backbuffers exist.
        unsafe {
            self.swapchain.ResizeBuffers(
                self.buffer_count,
                w,
                h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                self.swapchain_flags,
            )
        }
        .map_err(|e| format!("IDXGISwapChain::ResizeBuffers: {e}"))?;
        self.fetch_backbuffer()?;
        self.configure_latency(policy, frames_ahead);
        self.allocate_staging(pixel_size, want_readable)?;
        self.generation = generation;
        self.just_resized = true;
        Ok(())
    }

    fn acquire(&mut self) -> WinAcquire {
        let n = self.buffers.len();
        if n == 0 {
            return WinAcquire::Lost;
        }
        let i = self.next_slot % n;
        self.next_slot = (i + 1) % n;
        let slot = &self.buffers[i];
        if !self.flip.wait_issued(slot.copy_seq) {
            return WinAcquire::Lost;
        }
        // Wait only on *this staging slot's* prior D3D11 CopyResource (3 frames old), and
        // skip attaching the cross-API semaphore entirely when the user-mode fence value
        // shows that copy is already complete. Forcing every frame to wait on `self.copy_seq`
        // serialized Vulkan -> D3D11 -> Vulkan across WDDM contexts (~1.0-1.7 ms idle bubble
        // per frame) and caused Intel iGPU DVFS to downclock; `Handover::AfterEnd` already
        // drains Vulkan between frames so D3D11 copies and flips immediately without bunching.
        let wait_timeline = if slot.copy_seq > 0
            // SAFETY: live `ID3D11Fence`.
            && unsafe { self.copy_done_fence.d3d_fence.GetCompletedValue() } < slot.copy_seq
        {
            Some((self.copy_done_fence.vk_semaphore, slot.copy_seq))
        } else {
            None
        };
        WinAcquire::Ready(WinAcquiredImage {
            image: slot.shared.vk_image,
            view: slot.shared.vk_view,
            extent: self.extent,
            format: vk::Format::B8G8R8A8_UNORM,
            readable: slot.shared.readable,
            generation: self.generation,
            index: i as u32,
            wait_timeline,
        })
    }

    fn present(
        &mut self,
        index: u32,
        vk_frame: u64,
        render_seq: u64,
        policy: PresentPolicy,
        tearing: bool,
    ) -> WinPresentResult {
        let Some(slot) = self.buffers.get_mut(index as usize) else {
            return WinPresentResult::Lost;
        };
        slot.shared.last_vk_frame = vk_frame;
        let post_resize = std::mem::take(&mut self.just_resized);
        let (sync_interval, flags) = match (policy, tearing && self.d3d.tearing_supported) {
            // On the first frame after creation or `ResizeBuffers`, submit tear-free mailbox
            // (`Present(0, 0)`) even under VSync so DWM immediately replaces any queued
            // pre-resize frame and latches the new size on the earliest VBlank instead of
            // displaying the old size for an extra refresh.
            (PresentPolicy::VSync, _) if post_resize => (0, DXGI_PRESENT(0)),
            (PresentPolicy::VSync, _) => (1, DXGI_PRESENT(0)),
            (PresentPolicy::NoVSync, true) => (0, DXGI_PRESENT_ALLOW_TEARING),
            (PresentPolicy::NoVSync, false) => (0, DXGI_PRESENT(0)),
        };
        let Some(backbuffer) = self.backbuffer.clone() else {
            eprintln!("[gpu] DXGI backbuffer missing during present");
            return WinPresentResult::Lost;
        };
        self.copy_seq += 1;
        slot.copy_seq = self.copy_seq;
        if self.flip.push(FlipJob {
            source: slot.shared.d3d_texture.clone(),
            backbuffer,
            render_seq,
            copy_seq: self.copy_seq,
            sync_interval,
            flags,
        }) {
            WinPresentResult::Presented
        } else {
            WinPresentResult::Lost
        }
    }

    fn wait_for_present(&mut self, frames_ahead: u64, timeout: Duration) {
        self.configure_latency(PresentPolicy::VSync, frames_ahead);
        if self.waitable.raw().is_invalid() {
            return;
        }
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: `waitable` is the swapchain's frame-latency waitable object.
        let _ = unsafe { WaitForSingleObject(self.waitable.raw(), ms) };
    }
}

impl Drop for WinDxgi {
    fn drop(&mut self) {
        self.wait_copy_idle();
        self.flip.stop();
        // Release the cached backbuffer and flush deferred D3D11 destruction before
        // `swapchain` drops so the HWND detaches cleanly before a Vulkan swapchain attaches.
        self.backbuffer = None;
        // SAFETY: live D3D11 immediate context and Vulkan device; wait for Vulkan idle
        // before fields (`buffers`, fences, swapchain, `d3d`) drop in declaration order.
        unsafe {
            self.d3d.context.Flush();
            let _ = self.gpu.device.device_wait_idle();
        }
    }
}

/// Active Windows flip-model presenter.
pub(crate) struct WinPresenter(WinPresenterInner);

enum WinPresenterInner {
    Composition(Box<WinComposition>),
    Dxgi(Box<WinDxgi>),
}

impl std::fmt::Debug for WinPresenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WinPresenter")
            .field("backend", &self.backend())
            .field("extent", &self.extent())
            .finish_non_exhaustive()
    }
}

impl WinPresenter {
    /// Creates a Windows flip-model presenter for `hwnd` according to `choice`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create(
        gpu: Arc<Gpu>,
        hwnd: isize,
        pixel_size: (u32, u32),
        policy: PresentPolicy,
        frames_ahead: u64,
        want_readable: bool,
        choice: PresentBackendChoice,
        generation: u32,
    ) -> Result<Self, String> {
        if !gpu.caps().win32_d3d11_interop {
            return Err("Vulkan device lacks Win32 D3D11 external memory/semaphore interop".into());
        }
        let luid = gpu
            .caps()
            .device_luid
            .ok_or_else(|| "Vulkan device did not report a valid LUID".to_owned())?;
        if hwnd == 0 {
            return Err("window has no Win32 HWND".to_owned());
        }
        let hwnd = HWND(hwnd as *mut c_void);
        match choice {
            PresentBackendChoice::Composition => {
                WinComposition::create(gpu, luid, hwnd, pixel_size, want_readable, generation)
                    .map(|c| WinPresenter(WinPresenterInner::Composition(Box::new(c))))
            }
            PresentBackendChoice::Dxgi => WinDxgi::create(
                gpu,
                luid,
                hwnd,
                pixel_size,
                policy,
                frames_ahead,
                want_readable,
                generation,
            )
            .map(|d| WinPresenter(WinPresenterInner::Dxgi(Box::new(d)))),
            PresentBackendChoice::Auto => {
                // Prefer DXGI flip-discard (`IDXGISwapChain3`): promotes windowed, maximised,
                // and fullscreen directly to `Hardware Composed: Independent Flip` with
                // `ALLOW_TEARING` on both Windows 10 and Windows 11, whereas `IPresentationManager`
                // v1 lacks `SetAllowTearing` and stays in 60 Hz-paced `Composed: Flip`.
                match WinDxgi::create(
                    gpu.clone(),
                    luid,
                    hwnd,
                    pixel_size,
                    policy,
                    frames_ahead,
                    want_readable,
                    generation,
                ) {
                    Ok(dxgi) => Ok(WinPresenter(WinPresenterInner::Dxgi(Box::new(dxgi)))),
                    Err(dxgi_err) => {
                        eprintln!(
                            "[gpu] DXGI flip-discard presentation unavailable ({dxgi_err}); trying Win11 Composition"
                        );
                        WinComposition::create(
                            gpu,
                            luid,
                            hwnd,
                            pixel_size,
                            want_readable,
                            generation,
                        )
                        .map(|c| WinPresenter(WinPresenterInner::Composition(Box::new(c))))
                    }
                }
            }
            PresentBackendChoice::Vulkan => Err("Vulkan WSI requested".to_owned()),
        }
    }

    pub(crate) fn backend(&self) -> PresentBackend {
        match &self.0 {
            WinPresenterInner::Composition(_) => PresentBackend::Composition,
            WinPresenterInner::Dxgi(_) => PresentBackend::Dxgi,
        }
    }

    pub(crate) fn format(&self) -> vk::Format {
        vk::Format::B8G8R8A8_UNORM
    }

    pub(crate) fn extent(&self) -> vk::Extent2D {
        match &self.0 {
            WinPresenterInner::Composition(c) => c.extent,
            WinPresenterInner::Dxgi(d) => d.extent,
        }
    }

    pub(crate) fn generation(&self) -> u32 {
        match &self.0 {
            WinPresenterInner::Composition(c) => c.generation,
            WinPresenterInner::Dxgi(d) => d.generation,
        }
    }

    pub(crate) fn images(&self) -> u32 {
        match &self.0 {
            WinPresenterInner::Composition(c) => c.buffers.len() as u32,
            WinPresenterInner::Dxgi(d) => d.buffer_count,
        }
    }

    pub(crate) fn present_mode(&self, policy: PresentPolicy, tearing: bool) -> vk::PresentModeKHR {
        match &self.0 {
            WinPresenterInner::Composition(_) => match policy {
                PresentPolicy::VSync => vk::PresentModeKHR::FIFO,
                PresentPolicy::NoVSync => vk::PresentModeKHR::MAILBOX,
            },
            WinPresenterInner::Dxgi(d) => match (policy, tearing && d.d3d.tearing_supported) {
                (PresentPolicy::VSync, _) => vk::PresentModeKHR::FIFO,
                (PresentPolicy::NoVSync, true) => vk::PresentModeKHR::IMMEDIATE,
                (PresentPolicy::NoVSync, false) => vk::PresentModeKHR::MAILBOX,
            },
        }
    }

    pub(crate) fn readable(&self) -> bool {
        match &self.0 {
            WinPresenterInner::Composition(c) => {
                c.buffers.first().is_some_and(|b| b.shared.readable)
            }
            WinPresenterInner::Dxgi(d) => d.buffers.first().is_some_and(|b| b.shared.readable),
        }
    }

    pub(crate) fn is_lost(&self) -> bool {
        match &self.0 {
            WinPresenterInner::Composition(c) => c.is_lost(),
            WinPresenterInner::Dxgi(_) => false,
        }
    }

    pub(crate) fn display_timing(&self) -> Option<DisplayTiming> {
        match &self.0 {
            WinPresenterInner::Composition(c) => c.display_timing,
            WinPresenterInner::Dxgi(_) => None,
        }
    }

    pub(crate) fn detail_note(&self) -> &'static str {
        match &self.0 {
            WinPresenterInner::Composition(c) => {
                if c.independent_flip_supported {
                    "composition, independent flip"
                } else {
                    "composition"
                }
            }
            WinPresenterInner::Dxgi(d) => {
                if d.d3d.tearing_supported {
                    "dxgi flip-discard, tearing"
                } else {
                    "dxgi flip-discard"
                }
            }
        }
    }

    pub(crate) fn resize(
        &mut self,
        pixel_size: (u32, u32),
        policy: PresentPolicy,
        frames_ahead: u64,
        want_readable: bool,
        generation: u32,
    ) -> Result<(), String> {
        match &mut self.0 {
            WinPresenterInner::Composition(c) => {
                c.allocate_buffers(pixel_size, want_readable, generation)
            }
            WinPresenterInner::Dxgi(d) => {
                d.resize(pixel_size, policy, frames_ahead, want_readable, generation)
            }
        }
    }

    pub(crate) fn acquire(&mut self, completed_vk_frame: u64, timeout: Duration) -> WinAcquire {
        match &mut self.0 {
            WinPresenterInner::Composition(c) => c.acquire(completed_vk_frame, timeout),
            WinPresenterInner::Dxgi(d) => d.acquire(),
        }
    }

    /// Reserves the next timeline value on the shared Vulkan -> D3D11 render fence so
    /// `FrameLoop::submit` can signal it inside `vkQueueSubmit2`.
    pub(crate) fn next_render_signal(&mut self) -> (vk::Semaphore, u64) {
        match &mut self.0 {
            WinPresenterInner::Composition(c) => {
                c.render_seq += 1;
                (c.render_fence.vk_semaphore, c.render_seq)
            }
            WinPresenterInner::Dxgi(d) => {
                d.render_seq += 1;
                (d.render_fence.vk_semaphore, d.render_seq)
            }
        }
    }

    pub(crate) fn present(
        &mut self,
        index: u32,
        vk_frame: u64,
        render_seq: u64,
        policy: PresentPolicy,
        tearing: bool,
    ) -> WinPresentResult {
        match &mut self.0 {
            WinPresenterInner::Composition(c) => c.present(index, vk_frame, render_seq),
            WinPresenterInner::Dxgi(d) => d.present(index, vk_frame, render_seq, policy, tearing),
        }
    }

    pub(crate) fn wait_for_present(&mut self, frames_ahead: u64, timeout: Duration) {
        match &mut self.0 {
            WinPresenterInner::Composition(c) => c.wait_for_present(frames_ahead, timeout),
            WinPresenterInner::Dxgi(d) => d.wait_for_present(frames_ahead, timeout),
        }
    }

    pub(crate) fn drain_present_timing(
        &mut self,
        policy: PresentPolicy,
        vrr_cap_active: bool,
        intervals: &mut [u64; 8],
        interval_count: &mut usize,
        samples: &mut u64,
        missed_refreshes: &mut u64,
    ) {
        if let WinPresenterInner::Composition(c) = &mut self.0 {
            c.drain_present_timing(
                policy,
                vrr_cap_active,
                intervals,
                interval_count,
                samples,
                missed_refreshes,
            );
        }
    }

    pub(crate) fn update_policy(&mut self, policy: PresentPolicy, frames_ahead: u64) {
        if let WinPresenterInner::Dxgi(d) = &mut self.0 {
            d.configure_latency(policy, frames_ahead);
        }
    }
}
