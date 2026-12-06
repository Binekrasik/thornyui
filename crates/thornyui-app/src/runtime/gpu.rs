//! The GPU side: one wgpu device shared by every window, and a wgpu surface per window.
//!
//! wgpu draws to a Wayland surface through raw pointers to the display and the `wl_surface`,
//! which is the only unsafe code in the crate. The runtime keeps both alive for as long as wgpu
//! uses them: the connection outlives the instance, and each window drops its [`Target`] before
//! its `wl_surface`.
//!
//! Errors wgpu does not hand back at a call site, such as validation failures inside a frame,
//! go to the log. When the device is lost, every window drops its surface and the next frame
//! opens a new device; after [`MAX_RESETS`] losses, or when no device can be opened at all, the
//! windows draw with the CPU instead.
//!
//! Colors always blend as sRGB values: a surface that only offers sRGB formats is drawn through
//! a non-sRGB view of the same images where the adapter allows it, so blending looks the same
//! on every target and in the CPU renderer.
#![expect(
    unsafe_code,
    reason = "wgpu takes Wayland surfaces as raw display and surface pointers"
)]
use super::GpuError as Error;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, RawDisplayHandle, RawWindowHandle,
    WaylandDisplayHandle, WaylandWindowHandle,
};
use std::{
    collections::HashMap,
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use thornyui::{Renderer, Rgba, Scene, wgpu};
use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};

/// The Wayland display as wgpu's instance sees it. Holding the connection keeps the display
/// alive for as long as the instance.
#[derive(Debug)]
struct Display {
    connection: Connection,
}

impl Display {
    fn raw(&self) -> Option<RawDisplayHandle> {
        let display = NonNull::new(self.connection.backend().display_ptr().cast::<c_void>())?;
        Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
            display,
        )))
    }
}

impl HasDisplayHandle for Display {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let raw = self.raw().ok_or(HandleError::Unavailable)?;
        // SAFETY: the display stays connected while `self.connection` exists, which is at least
        // as long as the returned borrow of `self`.
        Ok(unsafe { DisplayHandle::borrow_raw(raw) })
    }
}

/// The device and everything made from it, created with the first window's surface.
struct Device {
    renderers: HashMap<wgpu::TextureFormat, Renderer>,
    logical: wgpu::Device,
    queue: wgpu::Queue,
    adapter: wgpu::Adapter,
    /// Set by wgpu's callback when the device is lost.
    lost: Arc<AtomicBool>,
}

/// How many times the device may be lost before the windows draw with the CPU for good.
const MAX_RESETS: u32 = 3;

pub(super) struct Gpu {
    device: Option<Device>,
    /// How many times the device was lost.
    resets: u32,
    /// Whether the GPU cannot draw, so the windows draw with the CPU.
    unusable: bool,
    display: Option<RawDisplayHandle>,
    connection: Connection,
    instance: wgpu::Instance,
    /// Whether the first window may switch the instance to OpenGL ES, which happens only when
    /// the environment chooses neither a backend nor an adapter.
    gl_fallback: bool,
}

/// What [`Gpu::present`] did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Presented {
    /// The frame went to the compositor.
    Yes,
    /// The surface was busy or out of date; try again soon.
    Retry,
    /// The frame could not be drawn and trying again will not help.
    No,
    /// The device is gone: drop every target and call [`Gpu::reset`].
    Lost,
}

/// How much larger than the window a swapchain grows while the window is resized interactively,
/// in buffer pixels per buffer scale. Reconfiguring a swapchain waits for the GPU to go idle and
/// replaces its images, which takes longer than drawing most frames.
const SLACK: u32 = 256;

/// A window's wgpu surface and its configuration.
pub(super) struct Target {
    surface: wgpu::Surface<'static>,
    window: RawWindowHandle,
    /// The swapchain's configuration. Its images can be larger than `content`.
    config: wgpu::SurfaceConfiguration,
    /// The physical size each frame draws, at the top-left corner of the swapchain's images.
    content: (u32, u32),
    configured: bool,
    /// The format frames are drawn in: the swapchain's own, or its non-sRGB view.
    view_format: wgpu::TextureFormat,
}

impl Target {
    /// The physical size each frame draws.
    pub(super) const fn size(&self) -> (u32, u32) {
        self.content
    }

    /// Whether the swapchain's images are larger than the frames, so the compositor has to be
    /// told which part of them to show.
    pub(super) const fn cropped(&self) -> bool {
        self.content.0 != self.config.width || self.content.1 != self.config.height
    }
}

impl Gpu {
    /// Starts wgpu on the primary backends (Vulkan on Linux), unless `WGPU_BACKEND` or
    /// `WGPU_ADAPTER_NAME` chooses, in which case every backend the environment allows is open.
    /// Validation layers stay off unless `WGPU_VALIDATION` asks for them, even in debug builds,
    /// because they cost memory and time on every call.
    pub(super) fn new(connection: &Connection) -> Self {
        let chosen = std::env::var_os("WGPU_BACKEND").is_some()
            || std::env::var_os("WGPU_ADAPTER_NAME").is_some();
        let backends = if chosen {
            wgpu::Backends::all()
        } else {
            wgpu::Backends::PRIMARY
        };
        Self {
            device: None,
            resets: 0,
            unusable: false,
            display: Display {
                connection: connection.clone(),
            }
            .raw(),
            connection: connection.clone(),
            instance: instance(connection, backends),
            gl_fallback: !chosen,
        }
    }

    /// Whether the windows should draw with the CPU, because no device works or the device was
    /// lost too often.
    pub(super) const fn is_unusable(&self) -> bool {
        self.unusable
    }

    /// Stops using the GPU: the windows draw with the CPU from now on.
    pub(super) fn give_up(&mut self) {
        self.unusable = true;
        self.device = None;
    }

    /// Drops the lost device, after every target was dropped; the next target opens a new one.
    pub(super) fn reset(&mut self) {
        self.device = None;
        self.resets += 1;
        if self.resets >= MAX_RESETS {
            log::error!("the graphics device was lost {MAX_RESETS} times; drawing with the CPU");
            self.unusable = true;
        }
    }

    /// Creates a wgpu surface for `surface`, sized `width` × `height` physical pixels.
    ///
    /// The first surface also picks the adapter and creates the device.
    ///
    /// # Safety contract
    /// The caller drops the target before destroying `surface`.
    pub(super) fn create_target(
        &mut self,
        surface: &WlSurface,
        transparent: bool,
        (width, height): (u32, u32),
    ) -> Result<Target, Error> {
        let pointer =
            NonNull::new(surface.id().as_ptr().cast::<c_void>()).ok_or(Error::NoSurfaceFormat)?;
        let window = RawWindowHandle::Wayland(WaylandWindowHandle::new(pointer));
        let wgpu_surface = if self.device.is_none() {
            let (wgpu_surface, adapter) = self.select_adapter(window)?;
            self.device = Some(Self::open_device(adapter)?);
            wgpu_surface
        } else {
            self.surface(window)?
        };
        let Some(device) = self.device.as_mut() else {
            return Err(Error::NoSurfaceFormat);
        };
        let capabilities = wgpu_surface.get_capabilities(&device.adapter);
        let format = surface_format(&capabilities.formats).ok_or(Error::NoSurfaceFormat)?;
        let present_mode = if capabilities
            .present_modes
            .contains(&wgpu::PresentMode::Mailbox)
        {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let alpha_mode = alpha_mode(&capabilities.alpha_modes, transparent);
        let view_formats = device
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
        let view_format = if view_formats {
            format.remove_srgb_suffix()
        } else {
            format
        };
        let info = device.adapter.get_info();
        log::info!(
            "drawing with {} ({:?}), {format:?} as {view_format:?}, {present_mode:?}, \
             {alpha_mode:?}",
            info.name,
            info.backend
        );
        device
            .renderers
            .entry(view_format)
            .or_insert_with(|| Renderer::new(&device.logical, view_format));
        let mut target = Target {
            surface: wgpu_surface,
            window,
            config: wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width: width.max(1),
                height: height.max(1),
                present_mode,
                desired_maximum_frame_latency: 2,
                alpha_mode,
                view_formats: if view_format == format {
                    Vec::new()
                } else {
                    vec![view_format]
                },
                color_space: wgpu::SurfaceColorSpace::Auto,
            },
            content: (width.max(1), height.max(1)),
            configured: false,
            view_format,
        };
        self.resize(&mut target, (width, height), None);
        Ok(target)
    }

    fn surface(&self, window: RawWindowHandle) -> Result<wgpu::Surface<'static>, Error> {
        create_surface(&self.instance, self.display, window)
    }

    /// Picks the adapter that draws every window, with a surface for `window`, the first one.
    ///
    /// A hardware adapter on the primary backends wins. Without one, which includes having no
    /// Vulkan driver at all, the OpenGL ES backend gets a turn, and its adapter wins unless it
    /// is a software one too. Starting OpenGL ES loads its driver, which costs tens of
    /// megabytes even when nothing draws with it.
    fn select_adapter(
        &mut self,
        window: RawWindowHandle,
    ) -> Result<(wgpu::Surface<'static>, wgpu::Adapter), Error> {
        let primary = self.surface(window).and_then(|surface| {
            let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env_or_default(
                &self.instance,
                Some(&surface),
            ))
            .map_err(Error::Adapter)?;
            Ok((surface, adapter))
        });
        let software =
            |adapter: &wgpu::Adapter| adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        if !self.gl_fallback
            || primary
                .as_ref()
                .is_ok_and(|(_, adapter)| !software(adapter))
        {
            return primary;
        }
        self.gl_fallback = false;
        let gl = instance(&self.connection, wgpu::Backends::GL);
        let gl_found = create_surface(&gl, self.display, window).and_then(|surface| {
            let adapter = pollster::block_on(gl.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::from_env().unwrap_or_default(),
                compatible_surface: Some(&surface),
                ..wgpu::RequestAdapterOptions::default()
            }))
            .map_err(Error::Adapter)?;
            Ok((surface, adapter))
        });
        match (primary, gl_found) {
            (Ok(primary), Ok((_, gl_adapter))) if software(&gl_adapter) => Ok(primary),
            (_, Ok(gl_found)) => {
                self.instance = gl;
                Ok(gl_found)
            }
            (Ok(primary), Err(_)) => Ok(primary),
            (Err(error), Err(_)) => Err(error),
        }
    }

    fn open_device(adapter: wgpu::Adapter) -> Result<Device, Error> {
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("thornyui windows"),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..wgpu::DeviceDescriptor::default()
        }))
        .map_err(Error::Device)?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&lost);
        device.set_device_lost_callback(move |reason, message| {
            log::error!("graphics device lost ({reason:?}): {message}");
            flag.store(true, Ordering::Relaxed);
        });
        device.on_uncaptured_error(Arc::new(|error| {
            log::error!("the graphics device reported an error: {error}");
        }));
        Ok(Device {
            renderers: HashMap::new(),
            logical: device,
            queue,
            adapter,
            lost,
        })
    }

    /// Matches `target` to a physical size. A zero size leaves it unconfigured.
    ///
    /// With `slack`, the buffer scale of a window being resized interactively, the swapchain
    /// keeps or grows to images up to [`SLACK`] buffer pixels per scale larger than the frames
    /// in each direction, so most sizes the resize passes through reuse it. The caller then
    /// crops the images to [`Target::size`]. Without it, the images match the frames exactly.
    pub(super) fn resize(
        &self,
        target: &mut Target,
        (width, height): (u32, u32),
        slack: Option<u32>,
    ) {
        let Some(device) = &self.device else {
            return;
        };
        if width == 0 || height == 0 {
            target.configured = false;
            return;
        }
        target.content = (width, height);
        let allocated = target
            .configured
            .then_some((target.config.width, target.config.height));
        let max = device.logical.limits().max_texture_dimension_2d;
        let Some(wanted) = swapchain_size((width, height), allocated, slack, max) else {
            return;
        };
        target.config.width = wanted.0;
        target.config.height = wanted.1;
        target.surface.configure(&device.logical, &target.config);
        target.configured = true;
    }

    fn recreate(&self, target: &mut Target) {
        let Some(device) = &self.device else {
            return;
        };
        match self.surface(target.window) {
            Ok(surface) => {
                target.surface = surface;
                target.surface.configure(&device.logical, &target.config);
                target.configured = true;
            }
            Err(error) => log::error!("could not recreate a window surface: {error}"),
        }
    }

    /// Draws `scene` into `target` over `clear` and presents it.
    pub(super) fn present(&mut self, target: &mut Target, scene: &Scene, clear: Rgba) -> Presented {
        if !target.configured {
            return Presented::No;
        }
        let Some(device) = &self.device else {
            return Presented::No;
        };
        if device.lost.load(Ordering::Relaxed) {
            return Presented::Lost;
        }
        let (frame, suboptimal) = match target.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Presented::Retry;
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                target.surface.configure(&device.logical, &target.config);
                return Presented::Retry;
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                self.recreate(target);
                return Presented::Retry;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                log::error!("a window surface rejected the frame");
                return Presented::No;
            }
        };
        let Some(device) = self.device.as_mut() else {
            return Presented::No;
        };
        let Some(renderer) = device.renderers.get_mut(&target.view_format) else {
            return Presented::No;
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(target.view_format),
            ..wgpu::TextureViewDescriptor::default()
        });
        renderer.render(
            &device.logical,
            &device.queue,
            &view,
            target.content.0,
            target.content.1,
            scene,
            Some(clear),
        );
        device.queue.present(frame);
        if suboptimal {
            target.surface.configure(&device.logical, &target.config);
        }
        Presented::Yes
    }
}

/// A wgpu instance on `backends` that draws to `connection`'s display.
fn instance(connection: &Connection, backends: wgpu::Backends) -> wgpu::Instance {
    let mut descriptor = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(Display {
        connection: connection.clone(),
    }));
    descriptor.backends = backends;
    descriptor.flags.remove(wgpu::InstanceFlags::VALIDATION);
    wgpu::Instance::new(descriptor.with_env())
}

fn create_surface(
    instance: &wgpu::Instance,
    display: Option<RawDisplayHandle>,
    window: RawWindowHandle,
) -> Result<wgpu::Surface<'static>, Error> {
    // SAFETY: the display outlives every instance (see `Display`), and the runtime drops every
    // `Target`, which owns this surface, before destroying its `wl_surface`.
    unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: display,
            raw_window_handle: window,
        })
    }
    .map_err(Error::Surface)
}

/// The image size a swapchain needs for `content`-sized frames, or `None` when its `allocated`
/// size will do. See [`Gpu::resize`] for `slack`; `max` is the largest texture side.
fn swapchain_size(
    (width, height): (u32, u32),
    allocated: Option<(u32, u32)>,
    slack: Option<u32>,
    max: u32,
) -> Option<(u32, u32)> {
    let Some(scale) = slack else {
        return (allocated != Some((width, height))).then_some((width, height));
    };
    let step = SLACK.saturating_mul(scale.max(1));
    let fits = |extent: u32, allocated: u32| extent <= allocated && allocated - extent <= 2 * step;
    if allocated.is_some_and(|(w, h)| fits(width, w) && fits(height, h)) {
        return None;
    }
    let grown = |extent: u32| {
        let grown = extent.div_ceil(step).saturating_add(1).saturating_mul(step);
        if grown <= max { grown } else { extent }
    };
    Some((grown(width), grown(height)))
}

/// The format of a window's swapchain: 8-bit sRGB-encoded color, as the renderer blends.
///
/// Surfaces may list float formats first, but wgpu presents `Rgba16Float` as linear extended
/// sRGB, which would brighten every color on a color-managed compositor.
pub(super) fn surface_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};
    [Bgra8Unorm, Rgba8Unorm, Bgra8UnormSrgb, Rgba8UnormSrgb]
        .into_iter()
        .find(|format| formats.contains(format))
        .or_else(|| formats.first().copied())
}

/// How the compositor treats the alpha channel: ignored for opaque windows, premultiplied (as the
/// renderer blends) for transparent ones.
pub(super) fn alpha_mode(
    modes: &[wgpu::CompositeAlphaMode],
    transparent: bool,
) -> wgpu::CompositeAlphaMode {
    use wgpu::CompositeAlphaMode::{Auto, Inherit, Opaque, PostMultiplied, PreMultiplied};
    let preferred: &[wgpu::CompositeAlphaMode] = if transparent {
        &[PreMultiplied, Inherit, PostMultiplied, Opaque]
    } else {
        &[Opaque, Inherit, PreMultiplied]
    };
    preferred
        .iter()
        .copied()
        .find(|mode| modes.contains(mode))
        .or_else(|| modes.first().copied())
        .unwrap_or(Auto)
}

#[cfg(test)]
mod tests {
    use super::{SLACK, alpha_mode, surface_format, swapchain_size};
    use thornyui::wgpu::{CompositeAlphaMode, TextureFormat};

    #[test]
    fn eight_bit_formats_win_over_float_and_srgb_ones() {
        let offered = [
            TextureFormat::Rgba16Float,
            TextureFormat::Bgra8UnormSrgb,
            TextureFormat::Rgba8Unorm,
        ];
        assert_eq!(surface_format(&offered), Some(TextureFormat::Rgba8Unorm));
        assert_eq!(
            surface_format(&[TextureFormat::Rgba16Float, TextureFormat::Bgra8UnormSrgb]),
            Some(TextureFormat::Bgra8UnormSrgb)
        );
        assert_eq!(
            surface_format(&[TextureFormat::Rgb10a2Unorm]),
            Some(TextureFormat::Rgb10a2Unorm)
        );
        assert_eq!(surface_format(&[]), None);
    }

    #[test]
    fn swapchains_match_frames_unless_resized_interactively() {
        assert_eq!(
            swapchain_size((640, 480), None, None, 8192),
            Some((640, 480))
        );
        assert_eq!(
            swapchain_size((640, 480), Some((640, 480)), None, 8192),
            None
        );
        assert_eq!(
            swapchain_size((640, 480), Some((1024, 768)), None, 8192),
            Some((640, 480))
        );
    }

    #[test]
    fn swapchains_keep_room_to_grow_while_resized_interactively() {
        // Rounded up to the step, in multiples of the buffer scale, plus one more step.
        assert_eq!(
            swapchain_size((640, 480), None, Some(1), 8192),
            Some((4 * SLACK, 3 * SLACK))
        );
        assert_eq!(
            swapchain_size((640, 480), None, Some(2), 8192),
            Some((6 * SLACK, 4 * SLACK))
        );
        // Sizes that fit reuse the swapchain; growing past it or shrinking far below it does not.
        assert_eq!(
            swapchain_size((640, 480), Some((640, 480)), Some(1), 8192),
            None
        );
        let allocated = Some((3 * SLACK, 3 * SLACK));
        assert_eq!(swapchain_size((700, 600), allocated, Some(1), 8192), None);
        assert_eq!(swapchain_size((260, 300), allocated, Some(1), 8192), None);
        assert_eq!(
            swapchain_size((800, 600), allocated, Some(1), 8192),
            Some((5 * SLACK, 4 * SLACK))
        );
        assert_eq!(
            swapchain_size((200, 600), allocated, Some(1), 8192),
            Some((2 * SLACK, 4 * SLACK))
        );
        // Never past the largest texture.
        assert_eq!(
            swapchain_size((8000, 600), None, Some(1), 8192),
            Some((8000, 4 * SLACK))
        );
    }

    #[test]
    fn transparent_windows_prefer_premultiplied_alpha() {
        let offered = [
            CompositeAlphaMode::Opaque,
            CompositeAlphaMode::PreMultiplied,
        ];
        assert_eq!(
            alpha_mode(&offered, true),
            CompositeAlphaMode::PreMultiplied
        );
        assert_eq!(alpha_mode(&offered, false), CompositeAlphaMode::Opaque);
        assert_eq!(
            alpha_mode(&[CompositeAlphaMode::Opaque], true),
            CompositeAlphaMode::Opaque
        );
        assert_eq!(alpha_mode(&[], true), CompositeAlphaMode::Auto);
    }
}
