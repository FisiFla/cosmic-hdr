// A GUI program: no console window, which would open on top of the test window.
#![windows_subsystem = "windows"]

//! winhdr: minimal Vulkan swapchain client for Windows. Creates a Win32 window
//! and a swapchain in an sRGB, PQ (HDR10) or scRGB colour space, and presents a
//! solid colour for a while. Windows twin of tools/vkhdr (Wayland).
//!
//! Usage: `winhdr <srgb|pq|scrgb> <R> <G> <B> [SECONDS]`
//! Env:   `VKHDR_MAX_NITS=<float>` calls vkSetHdrMetadataEXT when available.

use std::env;
use std::ffi::{c_char, CStr};
use std::process::ExitCode;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use ash::vk::{self, Handle};
use ash::{ext, khr};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, IsWindow, PeekMessageW, PostQuitMessage, RegisterClassW, TranslateMessage,
    CW_USEDEFAULT, MSG, PM_REMOVE, WM_CLOSE, WM_DESTROY, WM_QUIT, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    WS_VISIBLE,
};

const USAGE: &str = "usage: winhdr <srgb|pq|scrgb> <R> <G> <B> [SECONDS]";
const DEFAULT_SECONDS: f64 = 6.0;
const DEFAULT_SIZE: (i32, i32) = (1280, 720);

#[derive(Clone, Copy, Debug)]
enum Mode {
    Srgb,
    Pq,
    Scrgb,
}

impl Mode {
    /// Colour space and acceptable formats, in preference order.
    fn candidates(self) -> (vk::ColorSpaceKHR, &'static [vk::Format]) {
        match self {
            Mode::Srgb => (
                vk::ColorSpaceKHR::SRGB_NONLINEAR,
                &[vk::Format::B8G8R8A8_UNORM, vk::Format::R8G8B8A8_UNORM],
            ),
            Mode::Pq => (
                vk::ColorSpaceKHR::HDR10_ST2084_EXT,
                &[
                    vk::Format::A2B10G10R10_UNORM_PACK32,
                    vk::Format::A2R10G10B10_UNORM_PACK32,
                    vk::Format::R16G16B16A16_SFLOAT,
                ],
            ),
            Mode::Scrgb => (
                vk::ColorSpaceKHR::EXTENDED_SRGB_LINEAR_EXT,
                &[vk::Format::R16G16B16A16_SFLOAT],
            ),
        }
    }
}

struct Args {
    mode: Mode,
    rgb: [f32; 3],
    seconds: f64,
    max_nits: Option<f32>,
}

fn parse_args() -> Result<Args, String> {
    let argv: Vec<String> = env::args().skip(1).collect();
    if argv.len() != 4 && argv.len() != 5 {
        return Err("expected 4 or 5 arguments".into());
    }
    let mode = match argv[0].as_str() {
        "srgb" => Mode::Srgb,
        "pq" => Mode::Pq,
        "scrgb" => Mode::Scrgb,
        other => return Err(format!("unknown mode {other:?}")),
    };
    let mut rgb = [0f32; 3];
    for (slot, text) in rgb.iter_mut().zip(&argv[1..4]) {
        *slot = text
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("bad colour value {text:?}"))?;
    }
    let seconds = match argv.get(4) {
        Some(text) => text
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| format!("bad SECONDS {text:?}"))?,
        None => DEFAULT_SECONDS,
    };
    let max_nits = match env::var("VKHDR_MAX_NITS") {
        Ok(text) => Some(
            text.parse::<f32>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or_else(|| format!("bad VKHDR_MAX_NITS {text:?}"))?,
        ),
        Err(_) => None,
    };
    Ok(Args { mode, rgb, seconds, max_nits })
}

/// Proton starts the program through a launcher that does not hand its
/// output on. With `WINHDR_LOG=<file>` everything printed goes to that file.
fn redirect_output() {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
    let Some(path) = env::var_os("WINHDR_LOG") else { return };
    let Ok(file) = std::fs::File::create(path) else { return };
    let handle = file.into_raw_handle();
    // SAFETY: the handle is an open file that is never closed; std looks the
    // standard handles up again on every write.
    unsafe {
        SetStdHandle(STD_OUTPUT_HANDLE, handle as _);
        SetStdHandle(STD_ERROR_HANDLE, handle as _);
    }
}

fn main() -> ExitCode {
    redirect_output();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("winhdr: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("winhdr: {e}");
            ExitCode::from(1)
        }
    }
}

// ---------------------------------------------------------------- Win32

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Leave the window alive here; run() destroys it after the Vulkan objects.
        WM_CLOSE | WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Creates a visible overlapped window whose client area is `width` x `height`.
fn create_window(width: i32, height: i32) -> Result<HWND, String> {
    // SAFETY: null name returns the handle of the running executable.
    let hinstance = unsafe { GetModuleHandleW(null()) };
    let class_name: Vec<u16> = "winhdr\0".encode_utf16().collect();
    let class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: null_mut(),
        hCursor: null_mut(),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
    };
    // SAFETY: class is fully initialised and the name buffer outlives the call.
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err("RegisterClassW failed".into());
    }
    // Window size includes the frame; grow the rectangle so the client area matches.
    let mut rect = RECT { left: 0, top: 0, right: width, bottom: height };
    // SAFETY: rect is a valid out/in parameter.
    unsafe { AdjustWindowRectEx(&mut rect, WS_OVERLAPPEDWINDOW, 0, 0) };
    let title: Vec<u16> = "winhdr\0".encode_utf16().collect();
    // SAFETY: class and title buffers are NUL-terminated and live for the call.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW failed".into());
    }
    Ok(hwnd)
}

fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: hwnd is a live window and rect is a valid out parameter.
    unsafe { GetClientRect(hwnd, &mut rect) };
    ((rect.right - rect.left) as u32, (rect.bottom - rect.top) as u32)
}

/// Dispatches all pending window messages. Returns true once WM_QUIT is seen.
fn pump_messages() -> bool {
    // SAFETY: MSG is plain data; zero is a valid bit pattern.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: msg is a valid out parameter; a null hwnd takes all thread messages.
    while unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
        if msg.message == WM_QUIT {
            return true;
        }
        // SAFETY: msg was filled in by PeekMessageW.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    false
}

// ---------------------------------------------------------------- Vulkan

/// Vulkan objects. Anything not yet created stays null or None; Drop destroys
/// what exists, in reverse order.
struct Gfx {
    entry: ash::Entry,
    instance: ash::Instance,
    surface_fn: khr::surface::Instance,
    surface: vk::SurfaceKHR,
    device: Option<ash::Device>,
    queue: vk::Queue,
    swapchain_fn: Option<khr::swapchain::Device>,
    hdr_fn: Option<ext::hdr_metadata::Device>,
    swapchain: vk::SwapchainKHR,
    pool: vk::CommandPool,
    cb: vk::CommandBuffer,
    fence: vk::Fence,
    image_available: vk::Semaphore,
    render_finished: vk::Semaphore,
}

impl Drop for Gfx {
    fn drop(&mut self) {
        // SAFETY: each handle was created from the matching device/instance
        // below, and is destroyed once, after the device is idle.
        unsafe {
            if let Some(dev) = &self.device {
                let _ = dev.device_wait_idle();
                if !self.image_available.is_null() {
                    dev.destroy_semaphore(self.image_available, None);
                }
                if !self.render_finished.is_null() {
                    dev.destroy_semaphore(self.render_finished, None);
                }
                if !self.fence.is_null() {
                    dev.destroy_fence(self.fence, None);
                }
                if !self.pool.is_null() {
                    dev.destroy_command_pool(self.pool, None);
                }
                if let Some(sc) = &self.swapchain_fn {
                    if !self.swapchain.is_null() {
                        sc.destroy_swapchain(self.swapchain, None);
                    }
                }
                dev.destroy_device(None);
            }
            if !self.surface.is_null() {
                self.surface_fn.destroy_surface(self.surface, None);
            }
            self.instance.destroy_instance(None);
        }
    }
}

fn vk_err(call: &str, e: vk::Result) -> String {
    format!("{call} failed: {e}")
}

fn has_ext(list: &[vk::ExtensionProperties], name: &CStr) -> bool {
    list.iter()
        .any(|p| unsafe { CStr::from_ptr(p.extension_name.as_ptr()) } == name)
}

fn is_resize_result(e: vk::Result) -> bool {
    e == vk::Result::ERROR_OUT_OF_DATE_KHR || e == vk::Result::SUBOPTIMAL_KHR
}

fn run(args: &Args) -> Result<u8, String> {
    // ---- Win32: create the window; its client area is the default size.
    let hwnd = create_window(DEFAULT_SIZE.0, DEFAULT_SIZE.1)?;
    // SAFETY: null name returns the handle of the running executable.
    let hinstance = unsafe { GetModuleHandleW(null()) };
    let want = client_size(hwnd);

    // ---- Vulkan instance and surface.
    // SAFETY: loads the system Vulkan loader; the Entry stays alive in Gfx.
    let entry = unsafe { ash::Entry::load() }.map_err(|e| format!("cannot load Vulkan loader: {e}"))?;
    // SAFETY: plain query.
    match unsafe { entry.try_enumerate_instance_version() }.map_err(|e| vk_err("vkEnumerateInstanceVersion", e))? {
        Some(v) if v >= vk::API_VERSION_1_1 => {}
        _ => return Err("Vulkan 1.1 loader required".into()),
    }
    // SAFETY: plain query.
    let inst_exts = unsafe { entry.enumerate_instance_extension_properties(None) }
        .map_err(|e| vk_err("vkEnumerateInstanceExtensionProperties", e))?;
    for required in [khr::surface::NAME, khr::win32_surface::NAME] {
        if !has_ext(&inst_exts, required) {
            return Err(format!("instance lacks {}", required.to_string_lossy()));
        }
    }
    let colorspace_ext = has_ext(&inst_exts, ext::swapchain_colorspace::NAME);
    let caps2_ext = has_ext(&inst_exts, khr::get_surface_capabilities2::NAME);
    let mut inst_ext_names: Vec<*const c_char> =
        vec![khr::surface::NAME.as_ptr(), khr::win32_surface::NAME.as_ptr()];
    if colorspace_ext {
        inst_ext_names.push(ext::swapchain_colorspace::NAME.as_ptr());
    }
    if caps2_ext {
        inst_ext_names.push(khr::get_surface_capabilities2::NAME.as_ptr());
    }
    let app_info = vk::ApplicationInfo::default()
        .application_name(c"winhdr")
        .api_version(vk::API_VERSION_1_1);
    let inst_info = vk::InstanceCreateInfo::default()
        .application_info(&app_info)
        .enabled_extension_names(&inst_ext_names);
    // SAFETY: create info is valid for the duration of the call.
    let instance = unsafe { entry.create_instance(&inst_info, None) }
        .map_err(|e| vk_err("vkCreateInstance", e))?;

    let mut gfx = Gfx {
        surface_fn: khr::surface::Instance::new(&entry, &instance),
        entry,
        instance,
        surface: vk::SurfaceKHR::default(),
        device: None,
        queue: vk::Queue::default(),
        swapchain_fn: None,
        hdr_fn: None,
        swapchain: vk::SwapchainKHR::default(),
        pool: vk::CommandPool::default(),
        cb: vk::CommandBuffer::default(),
        fence: vk::Fence::default(),
        image_available: vk::Semaphore::default(),
        render_finished: vk::Semaphore::default(),
    };

    // SAFETY: hinstance and hwnd stay valid until the window is destroyed in
    // teardown below, which happens after `gfx` is dropped.
    let win_info = vk::Win32SurfaceCreateInfoKHR::default()
        .hinstance(hinstance as _)
        .hwnd(hwnd as _);
    let win_fn = khr::win32_surface::Instance::new(&gfx.entry, &gfx.instance);
    // SAFETY: valid create info, see above.
    gfx.surface = unsafe { win_fn.create_win32_surface(&win_info, None) }
        .map_err(|e| vk_err("vkCreateWin32SurfaceKHR", e))?;

    // ---- Physical device: first with a graphics queue that can present.
    // SAFETY: handles are valid; queries only.
    let physical_devices = unsafe { gfx.instance.enumerate_physical_devices() }
        .map_err(|e| vk_err("vkEnumeratePhysicalDevices", e))?;
    let mut picked: Option<(vk::PhysicalDevice, u32)> = None;
    for &pd in &physical_devices {
        // SAFETY: queries only.
        let families = unsafe { gfx.instance.get_physical_device_queue_family_properties(pd) };
        for (index, family) in families.iter().enumerate() {
            let index = index as u32;
            if !family.queue_flags.contains(vk::QueueFlags::GRAPHICS) {
                continue;
            }
            // SAFETY: query only.
            let ok = unsafe { gfx.surface_fn.get_physical_device_surface_support(pd, index, gfx.surface) }
                .map_err(|e| vk_err("vkGetPhysicalDeviceSurfaceSupportKHR", e))?;
            if ok {
                picked = Some((pd, index));
                break;
            }
        }
        if picked.is_some() {
            break;
        }
    }
    let (pd, family) = picked.ok_or("no physical device can present to this surface")?;
    // SAFETY: query only.
    let props = unsafe { gfx.instance.get_physical_device_properties(pd) };
    // SAFETY: device_name is a NUL-terminated string per the Vulkan spec.
    let dev_name = unsafe { CStr::from_ptr(props.device_name.as_ptr()) }.to_string_lossy();
    println!("device: {dev_name}");

    // ---- Logical device.
    // SAFETY: query only.
    let dev_exts = unsafe { gfx.instance.enumerate_device_extension_properties(pd) }
        .map_err(|e| vk_err("vkEnumerateDeviceExtensionProperties", e))?;
    let hdr_ext = has_ext(&dev_exts, ext::hdr_metadata::NAME);
    let mut dev_ext_names: Vec<*const c_char> = vec![khr::swapchain::NAME.as_ptr()];
    if hdr_ext {
        dev_ext_names.push(ext::hdr_metadata::NAME.as_ptr());
    }
    let priorities = [1.0f32];
    let queue_infos = [vk::DeviceQueueCreateInfo::default()
        .queue_family_index(family)
        .queue_priorities(&priorities)];
    let dev_info = vk::DeviceCreateInfo::default()
        .queue_create_infos(&queue_infos)
        .enabled_extension_names(&dev_ext_names);
    // SAFETY: create info valid for the call.
    let device = unsafe { gfx.instance.create_device(pd, &dev_info, None) }
        .map_err(|e| vk_err("vkCreateDevice", e))?;
    // SAFETY: family and index were just requested in queue_infos.
    gfx.queue = unsafe { device.get_device_queue(family, 0) };
    gfx.swapchain_fn = Some(khr::swapchain::Device::new(&gfx.instance, &device));
    if hdr_ext {
        gfx.hdr_fn = Some(ext::hdr_metadata::Device::new(&gfx.instance, &device));
    }
    gfx.device = Some(device);

    // ---- Surface formats and choice.
    // SAFETY: query only.
    let caps = unsafe { gfx.surface_fn.get_physical_device_surface_capabilities(pd, gfx.surface) }
        .map_err(|e| vk_err("vkGetPhysicalDeviceSurfaceCapabilitiesKHR", e))?;
    // SAFETY: query only.
    let formats = unsafe { gfx.surface_fn.get_physical_device_surface_formats(pd, gfx.surface) }
        .map_err(|e| vk_err("vkGetPhysicalDeviceSurfaceFormatsKHR", e))?;
    for f in &formats {
        println!("offered: {:?} {:?}", f.format, f.color_space);
    }
    if !colorspace_ext {
        println!("note: VK_EXT_swapchain_colorspace not offered by the instance");
    }
    let (want_cs, want_formats) = args.mode.candidates();
    let chosen = want_formats.iter().find_map(|&fmt| {
        formats
            .iter()
            .find(|f| f.format == fmt && f.color_space == want_cs)
            .copied()
    });
    let Some(chosen) = chosen else {
        let names: Vec<String> = want_formats.iter().map(|f| format!("{f:?}")).collect();
        eprintln!(
            "winhdr: no acceptable surface format for mode {:?} ({:?}); need one of: {}",
            args.mode,
            want_cs,
            names.join(", ")
        );
        return Ok(3);
    };
    println!("chosen: {:?} {:?}", chosen.format, chosen.color_space);

    // ---- Swapchain.
    let extent = if caps.current_extent.width != u32::MAX {
        caps.current_extent
    } else {
        vk::Extent2D {
            width: want.0.clamp(caps.min_image_extent.width, caps.max_image_extent.width),
            height: want.1.clamp(caps.min_image_extent.height, caps.max_image_extent.height),
        }
    };
    let mut image_count = caps.min_image_count + 1;
    if caps.max_image_count > 0 && image_count > caps.max_image_count {
        image_count = caps.max_image_count;
    }
    let alpha_candidates = [
        vk::CompositeAlphaFlagsKHR::OPAQUE,
        vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
        vk::CompositeAlphaFlagsKHR::POST_MULTIPLIED,
        vk::CompositeAlphaFlagsKHR::INHERIT,
    ];
    let composite_alpha = alpha_candidates
        .into_iter()
        .find(|f| caps.supported_composite_alpha.contains(*f))
        .ok_or("surface reports no composite alpha mode")?;
    let sc_info = vk::SwapchainCreateInfoKHR::default()
        .surface(gfx.surface)
        .min_image_count(image_count)
        .image_format(chosen.format)
        .image_color_space(chosen.color_space)
        .image_extent(extent)
        .image_array_layers(1)
        .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_DST)
        .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
        .pre_transform(caps.current_transform)
        .composite_alpha(composite_alpha)
        .present_mode(vk::PresentModeKHR::FIFO)
        .clipped(true);
    let sc_fn = gfx.swapchain_fn.as_ref().ok_or("swapchain loader missing")?;
    // SAFETY: create info valid for the call.
    gfx.swapchain = unsafe { sc_fn.create_swapchain(&sc_info, None) }
        .map_err(|e| vk_err("vkCreateSwapchainKHR", e))?;
    // SAFETY: handle just created.
    let images = unsafe { sc_fn.get_swapchain_images(gfx.swapchain) }
        .map_err(|e| vk_err("vkGetSwapchainImagesKHR", e))?;
    println!(
        "swapchain: {}x{} images={} present=FIFO",
        extent.width,
        extent.height,
        images.len()
    );

    if let Some(nits) = args.max_nits {
        match &gfx.hdr_fn {
            Some(hdr) => {
                let xy = |x, y| vk::XYColorEXT { x, y };
                let md = vk::HdrMetadataEXT {
                    display_primary_red: xy(0.708, 0.292),
                    display_primary_green: xy(0.170, 0.797),
                    display_primary_blue: xy(0.131, 0.046),
                    white_point: xy(0.3127, 0.3290),
                    max_luminance: nits,
                    min_luminance: 0.005,
                    max_content_light_level: nits,
                    max_frame_average_light_level: nits / 2.0,
                    ..Default::default()
                };
                // SAFETY: one swapchain and one metadata entry, matching lengths.
                unsafe { hdr.set_hdr_metadata(&[gfx.swapchain], &[md]) };
                println!("vkSetHdrMetadataEXT: called (max_nits={nits})");
            }
            None => println!("vkSetHdrMetadataEXT: not called (VK_EXT_hdr_metadata not offered)"),
        }
    }

    // ---- Command pool, command buffer, sync objects.
    let device = gfx.device.as_ref().ok_or("device missing")?;
    let pool_info = vk::CommandPoolCreateInfo::default()
        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER)
        .queue_family_index(family);
    // SAFETY: create info valid for the call.
    gfx.pool = unsafe { device.create_command_pool(&pool_info, None) }
        .map_err(|e| vk_err("vkCreateCommandPool", e))?;
    let alloc_info = vk::CommandBufferAllocateInfo::default()
        .command_pool(gfx.pool)
        .level(vk::CommandBufferLevel::PRIMARY)
        .command_buffer_count(1);
    // SAFETY: pool was just created.
    gfx.cb = unsafe { device.allocate_command_buffers(&alloc_info) }
        .map_err(|e| vk_err("vkAllocateCommandBuffers", e))?[0];
    // SAFETY: create infos are default-initialised plain structs.
    unsafe {
        gfx.fence = device
            .create_fence(&vk::FenceCreateInfo::default(), None)
            .map_err(|e| vk_err("vkCreateFence", e))?;
        gfx.image_available = device
            .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
            .map_err(|e| vk_err("vkCreateSemaphore", e))?;
        gfx.render_finished = device
            .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
            .map_err(|e| vk_err("vkCreateSemaphore", e))?;
    }

    // ---- Frame loop.
    let sc_fn = gfx.swapchain_fn.as_ref().ok_or("swapchain loader missing")?;
    let (r, g, b) = (args.rgb[0], args.rgb[1], args.rgb[2]);
    let limit = Duration::from_secs_f64(args.seconds);
    let start = Instant::now();
    let mut presented: u64 = 0;
    let (mut warned_acquire, mut warned_present) = (false, false);
    let mut closed = false;

    while start.elapsed() < limit && !closed {
        // SAFETY: swapchain and semaphore are live; timeout is unbounded but
        // the compositor-side FIFO keeps this moving.
        let index = match unsafe {
            sc_fn.acquire_next_image(gfx.swapchain, u64::MAX, gfx.image_available, vk::Fence::null())
        } {
            Ok((index, _suboptimal)) => index,
            Err(e) if is_resize_result(e) => {
                if !warned_acquire {
                    println!("note: acquire returned {e:?}; continuing with the same swapchain");
                    warned_acquire = true;
                }
                continue;
            }
            Err(e) => return Err(vk_err("vkAcquireNextImageKHR", e)),
        };
        let image = *images.get(index as usize).ok_or("acquired image index out of range")?;

        record(device, gfx.cb, image, r, g, b)?;

        let wait = [gfx.image_available];
        let stages = [vk::PipelineStageFlags::TRANSFER];
        let signal = [gfx.render_finished];
        let cbs = [gfx.cb];
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(&wait)
            .wait_dst_stage_mask(&stages)
            .command_buffers(&cbs)
            .signal_semaphores(&signal);
        // SAFETY: fence is unsignalled on entry (created unsignalled, reset below).
        unsafe {
            device
                .queue_submit(gfx.queue, &[submit], gfx.fence)
                .map_err(|e| vk_err("vkQueueSubmit", e))?;
            device
                .wait_for_fences(&[gfx.fence], true, u64::MAX)
                .map_err(|e| vk_err("vkWaitForFences", e))?;
            device
                .reset_fences(&[gfx.fence])
                .map_err(|e| vk_err("vkResetFences", e))?;
        }

        let swapchains = [gfx.swapchain];
        let indices = [index];
        let present = vk::PresentInfoKHR::default()
            .wait_semaphores(&signal)
            .swapchains(&swapchains)
            .image_indices(&indices);
        // SAFETY: queue and present info are valid.
        match unsafe { sc_fn.queue_present(gfx.queue, &present) } {
            Ok(suboptimal) => {
                presented += 1;
                if suboptimal && !warned_present {
                    println!("note: present reported SUBOPTIMAL; continuing with the same swapchain");
                    warned_present = true;
                }
            }
            Err(e) if is_resize_result(e) => {
                if !warned_present {
                    println!("note: present returned {e:?}; continuing with the same swapchain");
                    warned_present = true;
                }
            }
            Err(e) => return Err(vk_err("vkQueuePresentKHR", e)),
        }

        closed |= pump_messages();
    }

    // SAFETY: device is valid; waiting makes all GPU work finished before teardown.
    unsafe { device.device_wait_idle() }.map_err(|e| vk_err("vkDeviceWaitIdle", e))?;
    println!("presented {presented} frames");

    // ---- Teardown: Vulkan first (via Drop), then the window.
    drop(gfx);
    // SAFETY: hwnd is a window handle; IsWindow guards against an already-destroyed one.
    if unsafe { IsWindow(hwnd) } != 0 {
        unsafe { DestroyWindow(hwnd) };
    }
    Ok(0)
}

/// Records: UNDEFINED -> TRANSFER_DST, clear to (r, g, b, 1), -> PRESENT_SRC.
fn record(device: &ash::Device, cb: vk::CommandBuffer, image: vk::Image, r: f32, g: f32, b: f32) -> Result<(), String> {
    let range = vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1);
    let barrier = |old, new, src_access, dst_access| {
        vk::ImageMemoryBarrier::default()
            .old_layout(old)
            .new_layout(new)
            .src_access_mask(src_access)
            .dst_access_mask(dst_access)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(range)
    };
    let to_transfer = barrier(
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::AccessFlags::empty(),
        vk::AccessFlags::TRANSFER_WRITE,
    );
    let to_present = barrier(
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::ImageLayout::PRESENT_SRC_KHR,
        vk::AccessFlags::TRANSFER_WRITE,
        vk::AccessFlags::empty(),
    );
    let begin = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
    let clear = vk::ClearColorValue { float32: [r, g, b, 1.0] };
    // SAFETY: cb is owned by this thread and not in flight (fence waited on);
    // all handles belong to `device`.
    unsafe {
        device
            .reset_command_buffer(cb, vk::CommandBufferResetFlags::empty())
            .map_err(|e| vk_err("vkResetCommandBuffer", e))?;
        device
            .begin_command_buffer(cb, &begin)
            .map_err(|e| vk_err("vkBeginCommandBuffer", e))?;
        device.cmd_pipeline_barrier(
            cb,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[to_transfer],
        );
        device.cmd_clear_color_image(cb, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &clear, &[range]);
        device.cmd_pipeline_barrier(
            cb,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[to_present],
        );
        device
            .end_command_buffer(cb)
            .map_err(|e| vk_err("vkEndCommandBuffer", e))?;
    }
    Ok(())
}
