//! Runs an [`App`] in a window: the event loop, the wgpu surface and frame presentation.
//!
//! Frames are drawn on demand. Input, a configure from the compositor or a state change asks
//! for one redraw, and on Wayland the redraw waits for the compositor's frame callback, so a
//! hidden window draws nothing.
use crate::{
    app::{App, AppContext, AppEvent, Settings},
    event::{Cursor, Input, Key, KeyEvent, Modifiers, PointerButton},
    ui::{Size, Ui, Unhandled},
    window::{ResizeEdge, WindowAction, WindowState, decorate},
};
use std::{fmt, sync::Arc};
use thornyui::{Bounds, Renderer, Scene, TextSystem, wgpu};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalPosition, LogicalSize, PhysicalSize},
    error::{EventLoopError, OsError},
    event::{ElementState, Ime, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key as WinitKey, NamedKey},
    window::{CursorIcon, Fullscreen, ResizeDirection, Window, WindowId},
};

/// Why the application could not start or keep running.
#[derive(Debug)]
pub enum Error {
    /// The event loop could not start, usually because no Wayland compositor is reachable.
    EventLoop(EventLoopError),
    /// The compositor refused to create the window.
    Window(OsError),
    /// wgpu could not draw to the window.
    Surface(wgpu::CreateSurfaceError),
    /// No graphics adapter can draw to the window.
    Adapter(wgpu::RequestAdapterError),
    /// The adapter refused to create a device.
    Device(wgpu::RequestDeviceError),
    /// The window's surface supports no texture format.
    NoSurfaceFormat,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EventLoop(error) => write!(f, "could not start the event loop: {error}"),
            Self::Window(error) => write!(f, "could not create the window: {error}"),
            Self::Surface(error) => write!(f, "could not draw to the window: {error}"),
            Self::Adapter(error) => {
                write!(f, "no graphics adapter can draw to the window: {error}")
            }
            Self::Device(error) => write!(f, "could not create a graphics device: {error}"),
            Self::NoSurfaceFormat => f.write_str("the window's surface supports no texture format"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::EventLoop(error) => Some(error),
            Self::Window(error) => Some(error),
            Self::Surface(error) => Some(error),
            Self::Adapter(error) => Some(error),
            Self::Device(error) => Some(error),
            Self::NoSurfaceFormat => None,
        }
    }
}

/// Opens a window for `app` and runs until the window closes or the app exits.
///
/// Call it from the main thread. wgpu's `WGPU_BACKEND` and `WGPU_ADAPTER_NAME` environment
/// variables choose the graphics adapter.
///
/// # Errors
/// Returns an error when no compositor, window or graphics device is available.
pub fn run<A: App>(app: A, settings: Settings) -> Result<(), Error> {
    let event_loop = EventLoop::new().map_err(Error::EventLoop)?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut runtime = Runtime::new(app, settings);
    event_loop.run_app(&mut runtime).map_err(Error::EventLoop)?;
    runtime.error.map_or(Ok(()), Err)
}

/// The GPU side of the window. Fields drop in order, so the surface goes before the window.
struct Gpu {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    configured: bool,
    renderer: Renderer,
    device: wgpu::Device,
    queue: wgpu::Queue,
    instance: wgpu::Instance,
    window: Arc<Window>,
}

impl Gpu {
    fn new(event_loop: &ActiveEventLoop, window: Arc<Window>) -> Result<Self, Error> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(
                Box::new(event_loop.owned_display_handle()),
            ));
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(Error::Surface)?;
        let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env_or_default(
            &instance,
            Some(&surface),
        ))
        .map_err(Error::Adapter)?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("thornyui window"),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..wgpu::DeviceDescriptor::default()
        }))
        .map_err(Error::Device)?;
        device.set_device_lost_callback(|reason, message| {
            log::error!("graphics device lost ({reason:?}): {message}");
        });

        let capabilities = surface.get_capabilities(&adapter);
        let format = surface_format(&capabilities.formats).ok_or(Error::NoSurfaceFormat)?;
        let present_mode = if capabilities
            .present_modes
            .contains(&wgpu::PresentMode::Mailbox)
        {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let alpha_mode = if capabilities
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::Opaque)
        {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            capabilities
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto)
        };
        let info = adapter.get_info();
        log::info!(
            "drawing with {} ({:?}), {format:?}, {present_mode:?}",
            info.name,
            info.backend
        );

        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: Vec::new(),
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        let renderer = Renderer::new(&device, format);
        let mut gpu = Self {
            surface,
            config,
            configured: false,
            renderer,
            device,
            queue,
            instance,
            window,
        };
        gpu.resize(size);
        Ok(gpu)
    }

    /// Matches the surface to the window's physical size. A zero size leaves it unconfigured
    /// until the window has an area again.
    fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            self.configured = false;
            return;
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.device, &self.config);
        self.configured = true;
    }

    fn recreate_surface(&mut self) {
        match self.instance.create_surface(Arc::clone(&self.window)) {
            Ok(surface) => {
                self.surface = surface;
                self.surface.configure(&self.device, &self.config);
                self.configured = true;
            }
            Err(error) => log::error!("could not recreate the window surface: {error}"),
        }
    }

    /// Draws `scene` and presents it. Returns whether a frame reached the compositor.
    fn present(&mut self, scene: &Scene, background: thornyui::Rgba) -> bool {
        if !self.configured {
            return false;
        }
        let (frame, suboptimal) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                self.window.request_redraw();
                return false;
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                self.window.request_redraw();
                return false;
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                self.recreate_surface();
                self.window.request_redraw();
                return false;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                log::error!("the window surface rejected the frame");
                return false;
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.renderer.render(
            &self.device,
            &self.queue,
            &view,
            self.config.width,
            self.config.height,
            scene,
            Some(background),
        );
        self.window.pre_present_notify();
        self.queue.present(frame);
        if suboptimal {
            self.surface.configure(&self.device, &self.config);
        }
        true
    }
}

/// The format to draw the window in: 8-bit sRGB-encoded color, as the renderer blends.
///
/// Surfaces may list float formats first, but wgpu presents `Rgba16Float` as linear extended
/// sRGB, which would brighten every color on a color-managed compositor.
fn surface_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};
    [Bgra8Unorm, Rgba8Unorm, Bgra8UnormSrgb, Rgba8UnormSrgb]
        .into_iter()
        .find(|format| formats.contains(format))
        .or_else(|| formats.first().copied())
}

struct Runtime<A: App> {
    app: A,
    settings: Settings,
    ui: Ui<A::Message>,
    text: TextSystem,
    scene: Scene,
    gpu: Option<Gpu>,
    window_state: WindowState,
    /// Whether the window last asked the compositor to draw its decorations.
    compositor_decorated: bool,
    actions: Vec<WindowAction>,
    cursor: Cursor,
    ime_area: Option<Bounds>,
    modifiers: Modifiers,
    named: Vec<(String, Bounds)>,
    error: Option<Error>,
}

impl<A: App> Runtime<A> {
    fn new(app: A, settings: Settings) -> Self {
        let window_state = WindowState {
            title: app.title(),
            resizable: settings.resizable,
            ..WindowState::default()
        };
        let mut runtime = Self {
            ui: Ui::new(app.theme()),
            app,
            settings,
            text: TextSystem::new(),
            scene: Scene::new(1.0),
            gpu: None,
            window_state,
            compositor_decorated: false,
            actions: Vec::new(),
            cursor: Cursor::Default,
            ime_area: None,
            modifiers: Modifiers::default(),
            named: Vec::new(),
            error: None,
        };
        runtime.rebuild();
        runtime
    }

    /// Builds the window's tree from the application's view and decorations, and tells the
    /// compositor who draws the decorations when that changed.
    fn rebuild(&mut self) {
        let decorations = self.app.decorations(&self.window_state);
        let compositor = decorations.is_compositor();
        if compositor != self.compositor_decorated {
            self.compositor_decorated = compositor;
            if let Some(window) = self.window() {
                log::debug!("asking the compositor to decorate the window: {compositor}");
                window.set_decorations(compositor);
            }
        }
        self.ui.set_window_state(self.window_state.clone());
        self.ui
            .set_root(decorate(decorations, self.app.view(), &self.window_state));
    }

    /// Reads the window's state after the compositor configured it, tells the application what
    /// changed and rebuilds the tree if anything did.
    fn sync_window_state(&mut self, event_loop: &ActiveEventLoop, window: &Window) {
        let mut state = self.window_state.clone();
        state.maximized = window.is_maximized();
        state.fullscreen = window.fullscreen().is_some();
        if !self.compositor_decorated {
            // The window asked to draw its own decorations; the compositor still decorates it
            // if it refused. Asking for compositor decorations keeps the last answer, so the
            // choice does not flip back and forth.
            state.compositor_decorations = window.is_decorated();
        }
        if state == self.window_state {
            return;
        }
        log::debug!(
            "window state: maximized {}, fullscreen {}, compositor decorations {}",
            state.maximized,
            state.fullscreen,
            state.compositor_decorations
        );
        let previous = std::mem::replace(&mut self.window_state, state);
        self.rebuild();
        if previous.maximized != self.window_state.maximized {
            self.app_event(
                event_loop,
                &AppEvent::Maximized(self.window_state.maximized),
            );
        }
        if previous.fullscreen != self.window_state.fullscreen {
            self.app_event(
                event_loop,
                &AppEvent::Fullscreen(self.window_state.fullscreen),
            );
        }
    }

    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Error> {
        let settings = &self.settings;
        let mut attributes = Window::default_attributes()
            .with_title(self.window_state.title.clone())
            .with_inner_size(LogicalSize::new(settings.size.width, settings.size.height))
            .with_resizable(settings.resizable)
            .with_decorations(self.compositor_decorated);
        if let Some(min) = settings.min_size {
            attributes = attributes.with_min_inner_size(LogicalSize::new(min.width, min.height));
        }
        #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
        if let Some(app_id) = &settings.app_id {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attributes = attributes.with_name(app_id.clone(), String::new());
        }
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .map_err(Error::Window)?,
        );
        let gpu = Gpu::new(event_loop, Arc::clone(&window))?;
        self.gpu = Some(gpu);
        self.sync_size(&window);
        window.request_redraw();
        Ok(())
    }

    /// Updates the interface to the window's current size and scale.
    fn sync_size(&mut self, window: &Window) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "scale factors are small positive numbers"
        )]
        let scale = window.scale_factor() as f32;
        let logical: LogicalSize<f32> = window.inner_size().to_logical(f64::from(scale));
        self.ui
            .resize(Size::new(logical.width, logical.height), scale);
    }

    fn window(&self) -> Option<Arc<Window>> {
        self.gpu.as_ref().map(|gpu| Arc::clone(&gpu.window))
    }

    fn input(&mut self, event_loop: &ActiveEventLoop, input: Input) {
        log::trace!("input {input:?}");
        let unhandled = self.ui.input(input, &mut self.text);
        let event = unhandled.map(|unhandled| match unhandled {
            Unhandled::Key(key) => AppEvent::Key(key),
            Unhandled::Text(text) => AppEvent::Text(text),
        });
        if let Some(event) = event {
            self.app_event(event_loop, &event);
        }
        self.settle(event_loop);
    }

    fn app_event(&mut self, event_loop: &ActiveEventLoop, event: &AppEvent) {
        if let Some(message) = self.app.event(event) {
            self.update(event_loop, vec![message]);
        }
    }

    /// Applies the widgets' messages, rebuilds the view after any, carries out window actions
    /// and asks for a frame when something visible changed.
    fn settle(&mut self, event_loop: &ActiveEventLoop) {
        let messages = self.ui.take_messages();
        self.update(event_loop, messages);
        let mut actions = self.ui.take_window_actions();
        actions.append(&mut self.actions);
        for action in actions {
            self.perform(event_loop, action);
        }
        let Some(window) = self.window() else {
            return;
        };
        self.ui.layout(&mut self.text);
        self.sync_cursor(&window);
        self.sync_ime(&window);
        self.log_named();
        if self.ui.needs_paint() {
            window.request_redraw();
        }
    }

    fn update(&mut self, event_loop: &ActiveEventLoop, messages: Vec<A::Message>) {
        if messages.is_empty() {
            return;
        }
        let mut cx = AppContext::default();
        for message in messages {
            self.app.update(message, &mut cx);
        }
        self.ui.set_theme(self.app.theme());
        let title = self.app.title();
        if title != self.window_state.title {
            if let Some(window) = self.window() {
                log::debug!("title {title:?}");
                window.set_title(&title);
            }
            self.window_state.title = title;
        }
        self.rebuild();
        self.actions.append(&mut cx.take_window_actions());
        if cx.exit_requested() {
            event_loop.exit();
        }
    }

    /// Asks the application whether to close, and closes if it agrees.
    fn close(&mut self, event_loop: &ActiveEventLoop) {
        log::debug!("close requested");
        if self.app.close_requested() {
            event_loop.exit();
        }
    }

    fn perform(&mut self, event_loop: &ActiveEventLoop, action: WindowAction) {
        log::debug!(target: "thornyui_app::window", "{action:?}");
        if action == WindowAction::Close {
            self.close(event_loop);
            return;
        }
        let Some(window) = self.window() else {
            return;
        };
        let result = match action {
            WindowAction::Drag => window.drag_window(),
            WindowAction::Resize(edge) => window.drag_resize_window(resize_direction(edge)),
            WindowAction::Minimize => {
                window.set_minimized(true);
                Ok(())
            }
            WindowAction::Maximize | WindowAction::Restore | WindowAction::ToggleMaximize => {
                let maximize = match action {
                    WindowAction::Maximize => true,
                    WindowAction::Restore => false,
                    _ => !window.is_maximized(),
                };
                window.set_maximized(maximize);
                Ok(())
            }
            WindowAction::Fullscreen(fullscreen) => {
                window.set_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)));
                Ok(())
            }
            WindowAction::ShowMenu { x, y } => {
                window.show_window_menu(LogicalPosition::new(x, y));
                Ok(())
            }
            WindowAction::Close => Ok(()),
        };
        if let Err(error) = result {
            log::warn!("the window system refused {action:?}: {error}");
        }
    }

    fn sync_cursor(&mut self, window: &Window) {
        let cursor = self.ui.cursor();
        if cursor != self.cursor {
            self.cursor = cursor;
            window.set_cursor(match cursor {
                Cursor::Default => CursorIcon::Default,
                Cursor::Text => CursorIcon::Text,
                Cursor::Pointer => CursorIcon::Pointer,
                Cursor::Resize(edge) => match edge {
                    ResizeEdge::Top => CursorIcon::NResize,
                    ResizeEdge::Bottom => CursorIcon::SResize,
                    ResizeEdge::Left => CursorIcon::WResize,
                    ResizeEdge::Right => CursorIcon::EResize,
                    ResizeEdge::TopLeft => CursorIcon::NwResize,
                    ResizeEdge::TopRight => CursorIcon::NeResize,
                    ResizeEdge::BottomLeft => CursorIcon::SwResize,
                    ResizeEdge::BottomRight => CursorIcon::SeResize,
                },
            });
        }
    }

    fn sync_ime(&mut self, window: &Window) {
        let area = self.ui.ime_area();
        if area == self.ime_area {
            return;
        }
        if area.is_some() != self.ime_area.is_some() {
            window.set_ime_allowed(area.is_some());
        }
        if let Some(area) = area {
            window.set_ime_cursor_area(
                LogicalPosition::new(area.x, area.y),
                LogicalSize::new(area.width, area.height),
            );
        }
        self.ime_area = area;
    }

    /// Logs where named elements sit after a layout, for automation and debugging.
    fn log_named(&mut self) {
        let named = self.ui.named();
        if named != self.named {
            log::debug!(target: "thornyui_app::automation", "layout");
            for (name, bounds) in &named {
                log::debug!(
                    target: "thornyui_app::automation",
                    "{name} {} {} {} {}",
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height
                );
            }
            self.named = named;
        }
    }

    fn redraw(&mut self) {
        self.ui.layout(&mut self.text);
        self.log_named();
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        let scale = self.ui.scale();
        if (self.scene.scale() - scale).abs() > f32::EPSILON {
            self.scene = Scene::new(scale);
        } else {
            self.scene.clear();
        }
        self.ui.paint(&mut self.scene, &mut self.text);
        let background = self.ui.theme().panel_fill;
        if gpu.present(&self.scene, background) {
            log::debug!(
                "presented {}x{} at scale {scale}",
                gpu.config.width,
                gpu.config.height
            );
        }
    }
}

impl<A: App> ApplicationHandler for Runtime<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        if let Err(error) = self.create_window(event_loop) {
            self.error = Some(error);
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.close(event_loop),
            WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::Resized(size) => {
                let Some(window) = self.window() else {
                    return;
                };
                log::debug!("resized to {}x{} physical", size.width, size.height);
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(size);
                }
                self.sync_size(&window);
                self.sync_window_state(event_loop, &window);
                let size = self.ui.size();
                self.app_event(event_loop, &AppEvent::Resized(size));
                self.settle(event_loop);
                window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                log::debug!("scale factor {scale_factor}");
                let Some(window) = self.window() else {
                    return;
                };
                self.sync_size(&window);
                self.sync_window_state(event_loop, &window);
                let scale = self.ui.scale();
                self.app_event(event_loop, &AppEvent::ScaleChanged(scale));
                self.settle(event_loop);
                window.request_redraw();
            }
            WindowEvent::Focused(focused) => {
                if focused != self.window_state.focused {
                    self.window_state.focused = focused;
                    self.rebuild();
                }
                self.input(event_loop, Input::WindowFocused(focused));
                self.app_event(event_loop, &AppEvent::Focused(focused));
                self.settle(event_loop);
            }
            WindowEvent::Occluded(false) => {
                if let Some(window) = self.window() {
                    window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.modifiers = Modifiers {
                    shift: state.shift_key(),
                    control: state.control_key(),
                    alt: state.alt_key(),
                    logo: state.super_key(),
                };
                self.input(event_loop, Input::Modifiers(self.modifiers));
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                let event = key_event(&event, self.modifiers);
                self.input(event_loop, Input::Key(event));
            }
            WindowEvent::Ime(Ime::Commit(text)) => self.input(event_loop, Input::Commit(text)),
            WindowEvent::Ime(Ime::Preedit(text, _)) => {
                self.input(event_loop, Input::Preedit(text));
            }
            WindowEvent::Ime(Ime::Disabled) => {
                self.input(event_loop, Input::Preedit(String::new()));
            }
            WindowEvent::CursorMoved { position, .. } => {
                let position: LogicalPosition<f32> =
                    position.to_logical(f64::from(self.ui.scale()));
                self.input(
                    event_loop,
                    Input::PointerMoved {
                        x: position.x,
                        y: position.y,
                    },
                );
            }
            WindowEvent::CursorLeft { .. } => self.input(event_loop, Input::PointerLeft),
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    MouseButton::Left => PointerButton::Left,
                    MouseButton::Right => PointerButton::Right,
                    MouseButton::Middle => PointerButton::Middle,
                    _ => PointerButton::Other,
                };
                self.input(
                    event_loop,
                    Input::PointerButton {
                        button,
                        pressed: state == ElementState::Pressed,
                    },
                );
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.gpu = None;
    }
}

const fn resize_direction(edge: ResizeEdge) -> ResizeDirection {
    match edge {
        ResizeEdge::Top => ResizeDirection::North,
        ResizeEdge::Bottom => ResizeDirection::South,
        ResizeEdge::Left => ResizeDirection::West,
        ResizeEdge::Right => ResizeDirection::East,
        ResizeEdge::TopLeft => ResizeDirection::NorthWest,
        ResizeEdge::TopRight => ResizeDirection::NorthEast,
        ResizeEdge::BottomLeft => ResizeDirection::SouthWest,
        ResizeEdge::BottomRight => ResizeDirection::SouthEast,
    }
}

fn key_event(event: &winit::event::KeyEvent, modifiers: Modifiers) -> KeyEvent {
    let key = match &event.logical_key {
        WinitKey::Named(named) => match named {
            NamedKey::Enter => Key::Enter,
            NamedKey::Tab => Key::Tab,
            NamedKey::Space => Key::Space,
            NamedKey::Backspace => Key::Backspace,
            NamedKey::Delete => Key::Delete,
            NamedKey::Escape => Key::Escape,
            NamedKey::ArrowLeft => Key::ArrowLeft,
            NamedKey::ArrowRight => Key::ArrowRight,
            NamedKey::ArrowUp => Key::ArrowUp,
            NamedKey::ArrowDown => Key::ArrowDown,
            NamedKey::Home => Key::Home,
            NamedKey::End => Key::End,
            NamedKey::PageUp => Key::PageUp,
            NamedKey::PageDown => Key::PageDown,
            _ => Key::Other,
        },
        WinitKey::Character(character) => Key::Character(character.to_string()),
        _ => Key::Other,
    };
    KeyEvent {
        key,
        pressed: event.state == ElementState::Pressed,
        repeat: event.repeat,
        text: event.text.as_ref().map(ToString::to_string),
        modifiers,
    }
}

#[cfg(test)]
mod tests {
    use super::surface_format;
    use thornyui::wgpu::TextureFormat;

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
}
