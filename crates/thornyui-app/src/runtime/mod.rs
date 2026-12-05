//! Runs an [`App`] on Wayland: the connection, every window's surface, the event loop and frame
//! presentation.
//!
//! The runtime talks to the compositor through smithay-client-toolkit. Each window is a
//! toplevel, a popup or a layer surface with its own widget tree, theme, scale and wgpu
//! surface; all windows share one graphics device and text system.
//!
//! Frames are drawn on demand. Input or a state change marks a window dirty, and the window draws
//! once its previous frame callback has fired, so a hidden window draws nothing. A configure or a
//! new scale is answered at once instead, because a compositor resizing a window waits for that
//! frame before it sends the next size. A frame that would show what the window already shows is
//! not presented. Animations draw once per frame callback while something on screen moves. A
//! widget that shows nothing new for a while, such as a scrollbar holding still before it fades,
//! asks for a frame at a later time, and the event loop sleeps until then.
//!
//! While the compositor resizes a toplevel interactively, the window's swapchain keeps room to
//! grow and its viewport crops the images to the window, so most sizes skip reconfiguring the
//! swapchain, which waits for the GPU to go idle.
mod desktop;
mod gpu;
mod icon;
mod keyboard;
mod surface;
mod tablet;
mod wayland;

use crate::{
    ClipboardRequest, Size, Ui, Unhandled, WidgetExt, WidgetId,
    app::{App, AppContext, AppEvent, Command},
    event::{Cursor, Input, Key, KeyEvent, Modifiers, PointerButton},
    scroll::{ScrollAxes, ScrollPolicy},
    settings::{
        KeyboardInteractivity, Layer, LayerSettings, PopupEdge, PopupPlacement, PopupSettings,
        ToplevelSettings, WindowId, WindowKind, WindowSettings,
    },
    text_edit::CursorBlink,
    widgets::scroll_view,
    window::{ResizeEdge, WindowAction, WindowState, decorate},
};
use gpu::{Gpu, Presented};
use smithay_client_toolkit::{
    compositor::CompositorState,
    data_device_manager::{
        DataDeviceManagerState, data_device::DataDevice, data_source::CopyPasteSource,
    },
    globals::GlobalData,
    output::OutputState,
    reexports::{
        calloop::{
            EventLoop, LoopHandle,
            channel::{self, Sender},
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::RegistryState,
    seat::{SeatState, pointer::ThemedPointer},
    shell::{
        WaylandSurface,
        wlr_layer::{self, LayerShell},
        xdg::{
            XdgPositioner, XdgShell, XdgSurface,
            popup::Popup,
            window::{DecorationMode, Window as XdgWindow, WindowConfigure, WindowDecorations},
        },
    },
    shm::Shm,
};
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    io::Read,
    time::{Duration, Instant},
};
use surface::{Applied, Frames, Role, Scale, Shape, Window};
use thornyui::{Bounds, Rgba, Scene, TextSystem, wgpu};
use wayland_client::{
    ConnectError, Connection, Proxy, QueueHandle,
    backend::ObjectId,
    globals::registry_queue_init,
    protocol::{wl_keyboard::WlKeyboard, wl_seat::WlSeat, wl_touch::WlTouch},
};
use wayland_protocols::{
    wp::{
        cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        tablet::zv2::client::{
            zwp_tablet_manager_v2::ZwpTabletManagerV2, zwp_tablet_seat_v2::ZwpTabletSeatV2,
        },
        text_input::zv3::client::{
            zwp_text_input_manager_v3::ZwpTextInputManagerV3,
            zwp_text_input_v3::{self, ZwpTextInputV3},
        },
        viewporter::client::wp_viewporter::WpViewporter,
    },
    xdg::{
        shell::client::{xdg_positioner, xdg_toplevel},
        toplevel_icon::v1::client::xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1,
    },
};

/// Why the application could not start or keep running.
#[derive(Debug)]
pub enum Error {
    /// No Wayland compositor is reachable.
    Connect(ConnectError),
    /// The compositor lacks a protocol the runtime needs, such as `xdg_wm_base`, or the
    /// connection failed while starting.
    Protocol(String),
    /// The event loop failed.
    EventLoop(String),
    /// wgpu could not draw to a window.
    Surface(wgpu::CreateSurfaceError),
    /// No graphics adapter can draw to the windows.
    Adapter(wgpu::RequestAdapterError),
    /// The adapter refused to create a device.
    Device(wgpu::RequestDeviceError),
    /// A window's surface supports no texture format.
    NoSurfaceFormat,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(error) => write!(f, "could not connect to a Wayland compositor: {error}"),
            Self::Protocol(error) => {
                write!(f, "the compositor cannot run this application: {error}")
            }
            Self::EventLoop(error) => write!(f, "the event loop failed: {error}"),
            Self::Surface(error) => write!(f, "could not draw to a window: {error}"),
            Self::Adapter(error) => {
                write!(f, "no graphics adapter can draw to the windows: {error}")
            }
            Self::Device(error) => write!(f, "could not create a graphics device: {error}"),
            Self::NoSurfaceFormat => f.write_str("a window's surface supports no texture format"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect(error) => Some(error),
            Self::Surface(error) => Some(error),
            Self::Adapter(error) => Some(error),
            Self::Device(error) => Some(error),
            Self::Protocol(_) | Self::EventLoop(_) | Self::NoSurfaceFormat => None,
        }
    }
}

/// Opens `settings` as the application's first window, [`WindowId::MAIN`], and runs until the
/// last window closes or the app exits.
///
/// [`App::start`] runs right after the first window is created, so it may open more windows,
/// including popups and layer surfaces that belong to the first one. Call `run` from the main
/// thread.
///
/// Windows draw with Vulkan, or with OpenGL ES where Vulkan has no hardware adapter. wgpu's
/// `WGPU_BACKEND` and `WGPU_ADAPTER_NAME` environment variables choose the graphics adapter
/// instead. The graphics API's validation layers stay off, in debug builds too, unless
/// `WGPU_VALIDATION=1` turns them on.
///
/// # Errors
/// Returns an error when no compositor, required protocol or graphics device is available.
pub fn run<A: App>(app: A, settings: impl Into<WindowSettings>) -> Result<(), Error> {
    let connection = Connection::connect_to_env().map_err(Error::Connect)?;
    let (globals, mut queue) = registry_queue_init::<State<A>>(&connection)
        .map_err(|error| Error::Protocol(error.to_string()))?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, State<A>> =
        EventLoop::try_new().map_err(|error| Error::EventLoop(error.to_string()))?;
    let (paste_tx, paste_rx) = channel::channel::<(WindowId, WidgetId, String)>();
    let mut state = State::new(
        app,
        &connection,
        &globals,
        qh,
        event_loop.handle(),
        paste_tx,
    )?;
    event_loop
        .handle()
        .insert_source(paste_rx, |event, (), state| {
            if let channel::Event::Msg((window_id, target, text)) = event {
                state.input(
                    window_id,
                    Input::Paste {
                        target: Some(target),
                        text,
                    },
                );
            }
        })
        .map_err(|error| Error::EventLoop(error.error.to_string()))?;
    // Learn the seats, outputs and icon sizes before the first window opens.
    queue
        .roundtrip(&mut state)
        .map_err(|error| Error::Protocol(error.to_string()))?;
    WaylandSource::new(connection.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|error| Error::EventLoop(error.error.to_string()))?;
    state.start(settings.into());
    loop {
        state.frame_work();
        if state.finished() {
            break;
        }
        let timeout = state.next_timeout();
        state.retry = false;
        event_loop
            .dispatch(timeout, &mut state)
            .map_err(|error| Error::EventLoop(error.to_string()))?;
    }
    state.shutdown();
    let _ = connection.flush();
    state.error.take().map_or(Ok(()), Err)
}

/// The compositor's globals the runtime uses.
struct Globals {
    registry: RegistryState,
    outputs: OutputState,
    compositor: CompositorState,
    xdg: XdgShell,
    layer_shell: Option<LayerShell>,
    shm: Shm,
    seats: SeatState,
    data_device_manager: Option<DataDeviceManagerState>,
    icons: Option<IconManager>,
    fractional: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    text_input: Option<ZwpTextInputManagerV3>,
    tablet: Option<ZwpTabletManagerV2>,
    cursor_shape: Option<WpCursorShapeManagerV1>,
}

struct IconManager {
    proxy: XdgToplevelIconManagerV1,
    /// The icon sizes the compositor prefers, after its last `done`.
    sizes: Vec<i32>,
    /// Sizes announced since the last `done`.
    pending: Vec<i32>,
}

/// An input method connection for the seat.
struct TextInput {
    proxy: ZwpTextInputV3,
    /// The window the input method is attached to.
    focus: Option<WindowId>,
    enabled: bool,
    multiline: bool,
    area: Option<Bounds>,
    preedit: Option<String>,
    commit: Option<String>,
}

/// The seat's devices and where they point.
#[derive(Default)]
struct Seat {
    handle: Option<WlSeat>,
    keyboard: Option<WlKeyboard>,
    pointer: Option<ThemedPointer>,
    touch: Option<WlTouch>,
    data_device: Option<DataDevice>,
    copy_source: Option<CopyPasteSource>,
    clipboard_text: Option<String>,
    text_input: Option<TextInput>,
    keyboard_focus: Option<WindowId>,
    /// The raw codes of the keys held down in the focused window. A press of a key already
    /// down is a repeat: compositors forward an input method's repeats as plain presses.
    keys_down: Vec<u32>,
    pointer_focus: Option<WindowId>,
    touch_focus: HashMap<i32, WindowId>,
    /// The seat's tablets and their tools.
    tablets: Option<ZwpTabletSeatV2>,
    tools: Vec<tablet::Tool>,
    modifiers: Modifiers,
    /// The serial of the last button, touch, stylus or key press, which grabs, moves and
    /// clipboard need.
    serial: Option<u32>,
    /// The cursor last shown, or `None` after the pointer entered a surface.
    cursor: Option<Cursor>,
    /// Whether the next button release belongs to a press that only dismissed popups.
    swallow_release: bool,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent runtime lifecycle and presentation flags"
)]
pub(crate) struct State<A: App> {
    windows: BTreeMap<WindowId, Window<A::Message>>,
    gpu: Gpu,
    seat: Seat,
    globals: Globals,
    app: A,
    text: TextSystem,
    surfaces: HashMap<ObjectId, WindowId>,
    qh: QueueHandle<Self>,
    connection: Connection,
    loop_handle: LoopHandle<'static, Self>,
    paste_tx: Sender<(WindowId, WidgetId, String)>,
    next_id: u64,
    started: bool,
    exit: bool,
    reduce_motion: bool,
    cursor_blink: CursorBlink,
    /// Whether a frame could not be presented and should be tried again soon.
    retry: bool,
    error: Option<Error>,
}

impl<A: App> State<A> {
    fn new(
        app: A,
        connection: &Connection,
        globals: &wayland_client::globals::GlobalList,
        qh: QueueHandle<Self>,
        loop_handle: LoopHandle<'static, Self>,
        paste_tx: Sender<(WindowId, WidgetId, String)>,
    ) -> Result<Self, Error> {
        let missing = |what: &str, error: &dyn fmt::Display| {
            Error::Protocol(format!("{what} is missing: {error}"))
        };
        let compositor = CompositorState::bind(globals, &qh)
            .map_err(|error| missing("wl_compositor", &error))?;
        let xdg = XdgShell::bind(globals, &qh).map_err(|error| missing("xdg_wm_base", &error))?;
        let shm = Shm::bind(globals, &qh).map_err(|error| missing("wl_shm", &error))?;
        let layer_shell = LayerShell::bind(globals, &qh).ok();
        let data_device_manager = DataDeviceManagerState::bind(globals, &qh).ok();
        let icons = globals
            .bind::<XdgToplevelIconManagerV1, _, _>(&qh, 1..=1, ())
            .ok()
            .map(|proxy| IconManager {
                proxy,
                sizes: Vec::new(),
                pending: Vec::new(),
            });
        let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()).ok();
        let fractional = viewporter.as_ref().and_then(|_| {
            globals
                .bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ())
                .ok()
        });
        let text_input = globals
            .bind::<ZwpTextInputManagerV3, _, _>(&qh, 1..=1, ())
            .ok();
        let tablet = globals
            .bind::<ZwpTabletManagerV2, _, _>(&qh, 1..=1, ())
            .ok();
        let cursor_shape = globals
            .bind::<WpCursorShapeManagerV1, _, _>(&qh, 1..=1, GlobalData)
            .ok();
        log::debug!(
            "protocols: layer shell {}, toplevel icons {}, fractional scale {}, text input {}, data device {}, tablet {}, cursor shape {}",
            layer_shell.is_some(),
            icons.is_some(),
            fractional.is_some(),
            text_input.is_some(),
            data_device_manager.is_some(),
            tablet.is_some(),
            cursor_shape.is_some()
        );
        Ok(Self {
            windows: BTreeMap::new(),
            gpu: Gpu::new(connection),
            seat: Seat::default(),
            globals: Globals {
                registry: RegistryState::new(globals),
                outputs: OutputState::new(globals, &qh),
                seats: SeatState::new(globals, &qh),
                compositor,
                xdg,
                layer_shell,
                shm,
                data_device_manager,
                icons,
                fractional,
                viewporter,
                text_input,
                tablet,
                cursor_shape,
            },
            app,
            text: TextSystem::new(),
            surfaces: HashMap::new(),
            qh,
            connection: connection.clone(),
            loop_handle,
            paste_tx,
            next_id: WindowId::MAIN.0,
            started: false,
            exit: false,
            reduce_motion: std::env::var_os("THORNYUI_REDUCE_MOTION").is_some(),
            cursor_blink: desktop::cursor_blink(),
            retry: false,
            error: None,
        })
    }

    fn start(&mut self, settings: WindowSettings) {
        let main = WindowId(self.next_id);
        self.next_id += 1;
        self.open(main, settings);
        let mut cx = AppContext::new(self.next_id, None, self.named());
        self.app.start(&mut cx);
        self.started = true;
        self.finish_update(&mut cx);
    }

    fn finished(&self) -> bool {
        self.exit || self.error.is_some() || (self.started && self.windows.is_empty())
    }

    /// Closes every window, dropping their wgpu surfaces before their Wayland surfaces.
    fn shutdown(&mut self) {
        let ids: Vec<WindowId> = self.windows.keys().rev().copied().collect();
        for id in ids {
            self.windows.remove(&id);
        }
        self.surfaces.clear();
    }

    fn window_for(
        &self,
        surface: &wayland_client::protocol::wl_surface::WlSurface,
    ) -> Option<WindowId> {
        self.surfaces.get(&surface.id()).copied()
    }

    // Opening and closing.

    /// Creates the window `id`. It appears once the compositor configures it.
    fn open(&mut self, id: WindowId, settings: WindowSettings) {
        log::debug!("window {id} opening as {:?}", settings.kind());
        let surface = self.globals.compositor.create_surface(&self.qh);
        let surface_id = surface.id();
        let kind = settings.kind();
        let mut state = WindowState::new(kind);
        let (role, shape, parent, requested, transparent, compositor_decorated) = match settings {
            WindowSettings::Toplevel(settings) => {
                state.title = self.app.title(id);
                state.resizable = settings.resizable;
                let compositor = self.app.decorations(id, &state).is_compositor();
                let role = self.open_toplevel(surface, &settings, &state.title, compositor);
                (
                    role,
                    Shape::Toplevel {
                        min_size: settings.min_size,
                        max_size: settings.max_size,
                    },
                    settings.parent,
                    settings.size,
                    settings.transparent,
                    compositor,
                )
            }
            WindowSettings::Popup(settings) => {
                let Some(role) = self.open_popup(surface, &settings) else {
                    self.app_event(id, &AppEvent::Closed);
                    return;
                };
                (
                    role,
                    Shape::Popup {
                        placement: settings.placement,
                        grab: settings.grab,
                    },
                    Some(settings.parent),
                    settings.placement.size,
                    settings.transparent,
                    false,
                )
            }
            WindowSettings::Layer(settings) => {
                let Some(role) = self.open_layer(surface, &settings) else {
                    self.app_event(id, &AppEvent::Closed);
                    return;
                };
                let (size, transparent) = (settings.size, settings.transparent);
                (role, Shape::Layer(settings), None, size, transparent, false)
            }
        };
        let wl_surface = role.wl_surface().clone();
        let fractional = self
            .globals
            .fractional
            .as_ref()
            .map(|manager| manager.get_fractional_scale(&wl_surface, &self.qh, id));
        let viewport = self
            .globals
            .viewporter
            .as_ref()
            .map(|viewporter| viewporter.get_viewport(&wl_surface, &self.qh, ()));
        let mut ui = Ui::new(self.app.theme(id));
        ui.set_reduce_motion(self.reduce_motion);
        ui.set_cursor_blink(self.cursor_blink);
        let window = Window {
            target: None,
            viewport,
            fractional,
            icon_buffers: None,
            role,
            shape,
            parent,
            ui,
            frames: Frames::default(),
            state,
            requested,
            suggested: (None, None),
            tiled: false,
            resizing: false,
            size: None,
            scale: Scale::Integer(1),
            applied: Applied::default(),
            transparent,
            compositor_decorated,
            icon: None,
            frame_pending: false,
            respond: false,
            frame_requested_at: None,
            dirty: true,
            cursor: Cursor::Default,
            logged_named: Vec::new(),
            position: None,
        };
        self.surfaces.insert(surface_id, id);
        self.windows.insert(id, window);
        if kind == WindowKind::Toplevel {
            self.sync_icon(id);
        }
        self.rebuild(id);
    }

    fn open_toplevel(
        &self,
        surface: wayland_client::protocol::wl_surface::WlSurface,
        settings: &ToplevelSettings,
        title: &str,
        compositor_decorated: bool,
    ) -> Role {
        let decorations = if compositor_decorated {
            WindowDecorations::RequestServer
        } else {
            WindowDecorations::RequestClient
        };
        let window = self
            .globals
            .xdg
            .create_window(surface, decorations, &self.qh);
        window.set_title(title);
        if let Some(app_id) = &settings.app_id {
            window.set_app_id(app_id.clone());
        }
        set_size_limits(
            &window,
            settings.resizable,
            settings.size,
            settings.min_size,
            settings.max_size,
        );
        if let Some(parent) = settings.parent.and_then(|parent| self.windows.get(&parent))
            && let Role::Toplevel(parent) = &parent.role
        {
            window.set_parent(Some(parent));
        }
        window.commit();
        Role::Toplevel(window)
    }

    fn open_popup(
        &self,
        surface: wayland_client::protocol::wl_surface::WlSurface,
        settings: &PopupSettings,
    ) -> Option<Role> {
        let Some(parent) = self.windows.get(&settings.parent) else {
            log::warn!(
                "cannot open a popup on window {}, which is not open",
                settings.parent
            );
            return None;
        };
        let positioner = self.positioner(&settings.placement)?;
        let parent_surface = match &parent.role {
            Role::Toplevel(window) => Some(window.xdg_surface()),
            Role::Popup(popup) => Some(popup.xdg_surface()),
            Role::Layer(_) => None,
        };
        let popup = match Popup::from_surface(
            parent_surface,
            &positioner,
            &self.qh,
            surface,
            &self.globals.xdg,
        ) {
            Ok(popup) => popup,
            Err(error) => {
                log::warn!("the compositor refused a popup: {error}");
                return None;
            }
        };
        if let Role::Layer(layer) = &parent.role {
            layer.get_popup(popup.xdg_popup());
        }
        if settings.grab {
            match (&self.seat.handle, self.seat.serial) {
                (Some(seat), Some(serial)) => popup.xdg_popup().grab(seat, serial),
                _ => log::warn!("a popup asked for a grab without a recent click or key press"),
            }
        }
        popup.wl_surface().commit();
        Some(Role::Popup(popup))
    }

    fn positioner(&self, placement: &PopupPlacement) -> Option<XdgPositioner> {
        let positioner = match XdgPositioner::new(&self.globals.xdg) {
            Ok(positioner) => positioner,
            Err(error) => {
                log::warn!("could not place a popup: {error}");
                return None;
            }
        };
        let (width, height) = logical_size(placement.size);
        positioner.set_size(to_i32(width).max(1), to_i32(height).max(1));
        let rect = placement.anchor_rect;
        positioner.set_anchor_rect(
            round(rect.x),
            round(rect.y),
            round(rect.width).max(1),
            round(rect.height).max(1),
        );
        positioner.set_anchor(anchor(placement.anchor));
        positioner.set_gravity(gravity(placement.gravity));
        positioner.set_offset(round(placement.offset.0), round(placement.offset.1));
        let constraints = placement.constraints;
        let mut adjustment = xdg_positioner::ConstraintAdjustment::empty();
        for (on, flag) in [
            (
                constraints.slide_x,
                xdg_positioner::ConstraintAdjustment::SlideX,
            ),
            (
                constraints.slide_y,
                xdg_positioner::ConstraintAdjustment::SlideY,
            ),
            (
                constraints.flip_x,
                xdg_positioner::ConstraintAdjustment::FlipX,
            ),
            (
                constraints.flip_y,
                xdg_positioner::ConstraintAdjustment::FlipY,
            ),
            (
                constraints.resize_x,
                xdg_positioner::ConstraintAdjustment::ResizeX,
            ),
            (
                constraints.resize_y,
                xdg_positioner::ConstraintAdjustment::ResizeY,
            ),
        ] {
            if on {
                adjustment |= flag;
            }
        }
        positioner.set_constraint_adjustment(adjustment);
        if placement.reactive && positioner.version() >= 3 {
            positioner.set_reactive();
        }
        Some(positioner)
    }

    fn open_layer(
        &self,
        surface: wayland_client::protocol::wl_surface::WlSurface,
        settings: &LayerSettings,
    ) -> Option<Role> {
        let Some(shell) = &self.globals.layer_shell else {
            log::warn!("the compositor has no layer shell, so the layer surface cannot open");
            return None;
        };
        let output = settings.output.as_ref().and_then(|name| {
            self.globals.outputs.outputs().find(|output| {
                self.globals
                    .outputs
                    .info(output)
                    .and_then(|info| info.name)
                    .as_ref()
                    == Some(name)
            })
        });
        let layer = shell.create_layer_surface(
            &self.qh,
            surface,
            layer_kind(settings.layer),
            Some(settings.namespace.clone()),
            output.as_ref(),
        );
        configure_layer(&layer, settings);
        layer.commit();
        Some(Role::Layer(layer))
    }

    /// Closes `id` and the popups that belong to it, children first, then reports each as
    /// closed.
    fn close(&mut self, id: WindowId) {
        if !self.windows.contains_key(&id) {
            return;
        }
        let mut order = Vec::new();
        self.collect_popups(id, &mut order);
        order.push(id);
        for &closing in &order {
            log::debug!("window {closing} closed");
            if let Some(window) = self.windows.remove(&closing) {
                self.surfaces.remove(&window.wl_surface().id());
                if window.kind() == WindowKind::Toplevel
                    && let (Some(icons), Role::Toplevel(toplevel)) =
                        (&self.globals.icons, &window.role)
                    && window.icon.is_some()
                {
                    icons.proxy.set_icon(toplevel.xdg_toplevel(), None);
                }
            }
            let seat = &mut self.seat;
            if seat.keyboard_focus == Some(closing) {
                seat.keyboard_focus = None;
            }
            if seat.pointer_focus == Some(closing) {
                seat.pointer_focus = None;
                seat.cursor = None;
            }
            seat.touch_focus
                .retain(|_, window_id| *window_id != closing);
            for tool in &mut seat.tools {
                tool.forget(closing);
            }
            if let Some(text_input) = &mut seat.text_input
                && text_input.focus == Some(closing)
            {
                text_input.focus = None;
                if text_input.enabled {
                    text_input.enabled = false;
                    text_input.proxy.disable();
                    text_input.proxy.commit();
                }
            }
        }
        for closed in order {
            self.app_event(closed, &AppEvent::Closed);
        }
    }

    /// Adds the popups that belong to `id` to `order`, deepest first.
    fn collect_popups(&self, id: WindowId, order: &mut Vec<WindowId>) {
        let children: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, window)| window.parent == Some(id) && window.kind() == WindowKind::Popup)
            .map(|(&child, _)| child)
            .collect();
        for child in children {
            self.collect_popups(child, order);
            order.push(child);
        }
    }

    /// Asks the application whether `id` may close, and closes it if so.
    fn request_close(&mut self, id: WindowId) {
        if !self.windows.contains_key(&id) {
            return;
        }
        log::debug!("window {id} close requested");
        if self.app.close_requested(id) {
            self.close(id);
        }
    }

    /// Whether `id` is `ancestor` or belongs to it through a chain of popup parents.
    /// The window keys typed into `focused` belong to: the newest grabbing popup that belongs
    /// to it, or `focused` itself. Compositors may keep keyboard focus on the toplevel while
    /// its menu holds a grab, and keys are meant for the menu.
    fn key_target(&self, focused: WindowId) -> WindowId {
        self.windows
            .iter()
            .rev()
            .find(|&(&id, window)| window.grabs() && self.descends_from(id, focused))
            .map_or(focused, |(&id, _)| id)
    }

    /// Whether `id` is `ancestor` or belongs to it through a chain of parents.
    fn descends_from(&self, mut id: WindowId, ancestor: WindowId) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.windows.get(&id).and_then(|window| window.parent) {
                Some(parent) => id = parent,
                None => return false,
            }
        }
    }

    // The application.

    /// Hands `event` about `id` to the application and applies the message it returns.
    fn app_event(&mut self, id: WindowId, event: &AppEvent) {
        if let Some(message) = self.app.event(id, event) {
            self.deliver(Some(id), vec![message]);
        }
    }

    /// Applies `messages` from `source`, then refreshes every window and carries out the
    /// application's requests.
    fn deliver(&mut self, source: Option<WindowId>, messages: Vec<A::Message>) {
        if messages.is_empty() {
            return;
        }
        let mut cx = AppContext::new(self.next_id, source, self.named());
        for message in messages {
            self.app.update(message, &mut cx);
        }
        self.refresh();
        self.finish_update(&mut cx);
    }

    /// Where every window's named elements sit after any pending layout or scroll re-arrange.
    fn named(&mut self) -> HashMap<WindowId, Vec<(String, Bounds)>> {
        let mut map = HashMap::new();
        for (&id, window) in &mut self.windows {
            window.ui.layout(&mut self.text);
            let named = window.ui.named();
            if !named.is_empty() {
                map.insert(id, named);
            }
        }
        map
    }

    fn finish_update(&mut self, cx: &mut AppContext) {
        self.next_id = self.next_id.max(cx.next_id());
        if cx.exit_requested() {
            self.exit = true;
        }
        for command in cx.take_commands() {
            match command {
                Command::Open(id, settings) => self.open(id, settings),
                Command::Close(id) => self.close(id),
                Command::Action(id, action) => self.perform(id, action),
            }
        }
    }

    /// Brings every window's theme, details and widgets up to date with the application.
    fn refresh(&mut self) {
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for id in ids {
            let Some(window) = self.windows.get_mut(&id) else {
                continue;
            };
            window.ui.set_theme(self.app.theme(id));
            if let Role::Toplevel(toplevel) = &window.role {
                let title = self.app.title(id);
                if title != window.state.title {
                    log::debug!("window {id} title {title:?}");
                    toplevel.set_title(title.clone());
                    window.state.title = title;
                }
                self.sync_icon(id);
            }
            self.rebuild(id);
        }
    }

    /// Sends the application's icon for the toplevel `id` when it changed.
    fn sync_icon(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let icon = self.app.icon(id);
        if icon == window.icon {
            return;
        }
        let (Some(icons), Role::Toplevel(toplevel)) = (&self.globals.icons, &window.role) else {
            window.icon = icon;
            return;
        };
        if let Some(value) = &icon {
            let (proxy, buffers) = icon::create(
                value,
                &icons.sizes,
                &icons.proxy,
                &self.globals.shm,
                &self.qh,
            );
            icons.proxy.set_icon(toplevel.xdg_toplevel(), Some(&proxy));
            proxy.destroy();
            log::debug!(
                "window {id} icon {:?} at {:?}",
                value.name(),
                icon::sizes(value, &icons.sizes)
            );
            window.icon_buffers = Some(buffers);
        } else {
            icons.proxy.set_icon(toplevel.xdg_toplevel(), None);
            log::debug!("window {id} icon removed");
            window.icon_buffers = None;
        }
        window.icon = icon;
        toplevel.wl_surface().commit();
    }

    /// Sends every toplevel's icon again, after the compositor changed its preferred sizes.
    fn resend_icons(&mut self) {
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for id in ids {
            if let Some(window) = self.windows.get_mut(&id) {
                window.icon = None;
            }
            self.sync_icon(id);
        }
    }

    /// Builds the tree of `id` from the application's view and, for toplevels, decorations, and
    /// tells the compositor who draws the decorations when that changed.
    fn rebuild(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let root = match &window.role {
            Role::Toplevel(toplevel) => {
                let decorations = self.app.decorations(id, &window.state);
                let compositor = decorations.is_compositor();
                if compositor != window.compositor_decorated {
                    window.compositor_decorated = compositor;
                    log::debug!("window {id} asks the compositor to decorate it: {compositor}");
                    toplevel.request_decoration_mode(Some(if compositor {
                        DecorationMode::Server
                    } else {
                        DecorationMode::Client
                    }));
                }
                decorate(decorations, self.app.view(id), &window.state)
            }
            Role::Popup(_) => scroll_view(self.app.view(id).key("thornyui.popup.inner"))
                .axes(ScrollAxes::Vertical)
                .policy(ScrollPolicy::OverflowOnly)
                .key("thornyui.popup"),
            Role::Layer(_) => self.app.view(id),
        };
        window.ui.set_window_state(window.state.clone());
        window.ui.set_root(root);
    }

    // Window actions.

    fn perform(&mut self, id: WindowId, action: WindowAction) {
        log::debug!(target: "thornyui_app::window", "window {id} {action:?}");
        if action == WindowAction::Close {
            self.request_close(id);
            return;
        }
        let Some(window) = self.windows.get_mut(&id) else {
            log::warn!("{action:?} for window {id}, which is not open");
            return;
        };
        let grab = self.seat.handle.as_ref().zip(self.seat.serial);
        let applied = match &window.role {
            Role::Toplevel(toplevel) => toplevel_action(
                toplevel,
                &mut window.state,
                &mut window.shape,
                &mut window.requested,
                window.size,
                action,
                grab,
            ),
            Role::Popup(popup) => popup_action(
                popup,
                &mut window.shape,
                action,
                &self.globals.xdg,
                self.next_id,
            ),
            Role::Layer(layer) => {
                layer_action(layer, &mut window.shape, &mut window.requested, action)
            }
        };
        if applied && let WindowAction::SetResizable(resizable) = action {
            // The title bar shows the maximize button and resize borders only when the window
            // can be resized, and a window that can no longer be resized keeps its size.
            let fixed = !resizable
                && !window.state.maximized
                && !window.state.fullscreen
                && !window.tiled
                && window.size.is_some();
            let size = logical_size(window.requested);
            if fixed {
                window.suggested = (None, None);
            }
            self.rebuild(id);
            if fixed {
                self.resize(id, size);
            }
            return;
        }
        if applied
            && window.kind() == WindowKind::Toplevel
            && let WindowAction::SetSize(_) = action
        {
            // Where the compositor leaves the size to the window, the new one applies now.
            let (width, height) = logical_size(window.requested);
            let size = (
                window.suggested.0.map_or(width, std::num::NonZeroU32::get),
                window.suggested.1.map_or(height, std::num::NonZeroU32::get),
            );
            if window.size.is_some() {
                self.resize(id, size);
            }
            return;
        }
        if !applied {
            log::warn!(
                "window {id} is a {:?}, which cannot carry out {action:?}",
                window.kind()
            );
        }
    }

    // Input.

    /// Routes `input` to the widgets of `id`, reports what they did not handle and applies their
    /// messages and window requests.
    fn input(&mut self, id: WindowId, input: Input) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        log::trace!("window {id} input {input:?}");
        let escape = matches!(
            &input,
            Input::Key(KeyEvent {
                key: Key::Escape,
                pressed: true,
                repeat: false,
                ..
            })
        );
        let unhandled = window.ui.input(input, &mut self.text);
        let grabs = window.grabs();
        if let Some(unhandled) = unhandled {
            let event = match unhandled {
                Unhandled::Key(key) => AppEvent::Key(key),
                Unhandled::Text(text) => AppEvent::Text(text),
            };
            self.app_event(id, &event);
            if escape && grabs {
                // Escape dismisses menus no widget used it for.
                self.close(id);
                return;
            }
        }
        self.settle(id);
    }

    /// Applies the messages, clipboard operations and window requests the widgets of `id` produced.
    fn settle(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let messages = window.ui.take_messages();
        let requests = window.ui.take_window_requests();
        let clipboard = window.ui.take_clipboard_requests();
        self.deliver(Some(id), messages);
        for request in clipboard {
            match request {
                ClipboardRequest::Copy(text) => self.copy_clipboard(text),
                ClipboardRequest::Paste(target) => self.request_paste(id, target),
            }
        }
        for request in requests {
            self.perform(id, request.into());
        }
    }

    fn copy_clipboard(&mut self, text: String) {
        self.seat.clipboard_text = Some(text);
        if let (Some(manager), Some(device), Some(serial)) = (
            &self.globals.data_device_manager,
            &self.seat.data_device,
            self.seat.serial,
        ) {
            let source = manager.create_copy_paste_source(
                &self.qh,
                ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"],
            );
            source.set_selection(device, serial);
            self.seat.copy_source = Some(source);
        }
    }

    fn request_paste(&mut self, window_id: WindowId, target: WidgetId) {
        // If we currently own the Wayland selection, paste directly from our buffer to avoid
        // round-tripping through a pipe to ourselves.
        if self.seat.copy_source.is_some() {
            if let Some(text) = self.seat.clipboard_text.clone() {
                self.input(
                    window_id,
                    Input::Paste {
                        target: Some(target),
                        text,
                    },
                );
            }
            return;
        }
        let offer = self
            .seat
            .data_device
            .as_ref()
            .and_then(|device| device.data().selection_offer());
        if let Some(offer) = offer {
            let mime = offer.with_mime_types(|mimes| {
                ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
                    .into_iter()
                    .find(|wanted| mimes.iter().any(|offered| offered == wanted))
                    .map(str::to_owned)
            });
            if let Some(mime) = mime
                && let Ok(mut pipe) = offer.receive(mime)
            {
                let _ = self.connection.flush();
                let tx = self.paste_tx.clone();
                std::thread::spawn(move || {
                    let mut bytes = Vec::new();
                    if pipe.read_to_end(&mut bytes).is_ok()
                        && let Ok(text) = String::from_utf8(bytes)
                    {
                        let _ = tx.send((window_id, target, text));
                    }
                });
                return;
            }
        }
        // Fallback to local in-memory clipboard if no Wayland offer was present.
        if let Some(text) = self.seat.clipboard_text.clone() {
            self.input(
                window_id,
                Input::Paste {
                    target: Some(target),
                    text,
                },
            );
        }
    }

    /// Ensures the seat has a `wl_data_device` when both seat and data device manager are bound.
    fn ensure_data_device(&mut self) {
        if self.seat.data_device.is_some() {
            return;
        }
        if let (Some(manager), Some(seat)) = (&self.globals.data_device_manager, &self.seat.handle)
        {
            self.seat.data_device = Some(manager.get_data_device(&self.qh, seat));
        }
    }

    /// Dismisses grabbing popups outside `id`; returns whether any popup was dismissed.
    fn dismiss_popups_outside(&mut self, id: WindowId) -> bool {
        let dismissed: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|&(&popup, window)| window.grabs() && !self.descends_from(id, popup))
            .map(|(&popup, _)| popup)
            .collect();
        if dismissed.is_empty() {
            return false;
        }
        for popup in dismissed {
            log::debug!("window {popup} dismissed by a click outside it");
            self.close(popup);
        }
        true
    }

    /// Keyboard focus entered or left `id`.
    fn focus(&mut self, id: WindowId, focused: bool) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        log::debug!("window {id} focused {focused}");
        if window.state.focused != focused {
            window.state.focused = focused;
            self.rebuild(id);
        }
        self.input(id, Input::WindowFocused(focused));
        self.app_event(id, &AppEvent::Focused(focused));
        self.settle(id);
    }

    /// A pointer button went down over `id`. Grabbing popups that `id` does not belong to close
    /// first, and the press only dismisses them.
    fn press(&mut self, id: WindowId, button: PointerButton) {
        if self.dismiss_popups_outside(id) {
            self.seat.swallow_release = true;
            return;
        }
        self.input(
            id,
            Input::PointerButton {
                button,
                pressed: true,
            },
        );
    }

    fn release(&mut self, id: WindowId, button: PointerButton) {
        if std::mem::take(&mut self.seat.swallow_release) {
            return;
        }
        self.input(
            id,
            Input::PointerButton {
                button,
                pressed: false,
            },
        );
    }

    // Configuration from the compositor.

    fn configure_toplevel(&mut self, id: WindowId, configure: &WindowConfigure) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        window.resizing = configure.is_resizing();
        window.tiled = configure.is_tiled_left()
            || configure.is_tiled_right()
            || configure.is_tiled_top()
            || configure.is_tiled_bottom();
        let fixed = !window.state.resizable
            && !configure.is_maximized()
            && !configure.is_fullscreen()
            && !window.tiled;
        // A window that cannot be resized keeps its size where the compositor allows it.
        window.suggested = if fixed {
            (None, None)
        } else {
            configure.new_size
        };
        let (width, height) = logical_size(window.requested);
        let size = (
            window.suggested.0.map_or(width, std::num::NonZeroU32::get),
            window.suggested.1.map_or(height, std::num::NonZeroU32::get),
        );
        let mut state = window.state.clone();
        state.maximized = configure.is_maximized();
        state.fullscreen = configure.is_fullscreen();
        if !window.compositor_decorated {
            // The window asked to draw its own decorations; the compositor still decorates it
            // if it refused. Asking for compositor decorations keeps the last answer, so the
            // choice does not flip back and forth.
            state.compositor_decorations = configure.decoration_mode == DecorationMode::Server;
        }
        let previous = std::mem::replace(&mut window.state, state);
        if previous != window.state {
            log::debug!(
                "window {id} state: maximized {}, fullscreen {}, compositor decorations {}",
                window.state.maximized,
                window.state.fullscreen,
                window.state.compositor_decorations
            );
            let (maximized, fullscreen) = (window.state.maximized, window.state.fullscreen);
            self.rebuild(id);
            if previous.maximized != maximized {
                self.app_event(id, &AppEvent::Maximized(maximized));
            }
            if previous.fullscreen != fullscreen {
                self.app_event(id, &AppEvent::Fullscreen(fullscreen));
            }
        }
        self.resize(id, size);
    }

    fn configure_popup(&mut self, id: WindowId, x: i32, y: i32, width: i32, height: i32) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        log::debug!("window {id} popup at {x} {y} {width} {height}");
        let moved = window.position != Some((x, y));
        window.position = Some((x, y));
        let size = (
            u32::try_from(width).unwrap_or(1).max(1),
            u32::try_from(height).unwrap_or(1).max(1),
        );
        if moved {
            #[expect(
                clippy::cast_precision_loss,
                reason = "popup positions are small logical coordinates"
            )]
            let event = AppEvent::Moved {
                x: x as f32,
                y: y as f32,
            };
            self.app_event(id, &event);
        }
        self.resize(id, size);
    }

    fn configure_layer(&mut self, id: WindowId, width: u32, height: u32) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        log::debug!("window {id} layer configured {width} {height}");
        let (requested_width, requested_height) = logical_size(window.requested);
        let size = (
            if width == 0 { requested_width } else { width },
            if height == 0 {
                requested_height
            } else {
                height
            },
        );
        self.resize(id, size);
    }

    /// Applies a configured logical size to `id` and reports it if it changed.
    fn resize(&mut self, id: WindowId, size: (u32, u32)) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let size = (size.0.max(1), size.1.max(1));
        window.dirty = true;
        window.respond = true;
        if window.size == Some(size) {
            return;
        }
        window.size = Some(size);
        #[expect(
            clippy::cast_precision_loss,
            reason = "window sizes are small logical sizes"
        )]
        let logical = Size::new(size.0 as f32, size.1 as f32);
        window.ui.resize(logical, window.scale.factor());
        log::debug!("window {id} resized to {} {}", size.0, size.1);
        self.app_event(id, &AppEvent::Resized(logical));
        self.settle(id);
    }

    fn set_scale(&mut self, id: WindowId, scale: Scale) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        if window.scale == scale {
            return;
        }
        window.scale = scale;
        window.dirty = true;
        window.respond = true;
        let factor = scale.factor();
        log::debug!("window {id} scale {factor}");
        let size = window.ui.size();
        window.ui.resize(size, factor);
        if window.size.is_some() {
            self.app_event(id, &AppEvent::ScaleChanged(factor));
            self.settle(id);
        }
    }

    // Frames.

    fn next_timeout(&self) -> Option<Duration> {
        if self.retry {
            return Some(Duration::from_millis(8));
        }
        let now = Instant::now();
        let mut timeout: Option<Duration> = None;
        for window in self.windows.values() {
            if window.ui.is_animating() {
                let want = if window.frame_pending {
                    Duration::from_millis(16)
                } else {
                    Duration::from_millis(1)
                };
                timeout = Some(timeout.map_or(want, |cur| cur.min(want)));
            }
            if let Some(wake) = window.ui.next_wake_at(now) {
                let want = wake
                    .saturating_duration_since(now)
                    .max(Duration::from_millis(1));
                timeout = Some(timeout.map_or(want, |cur| cur.min(want)));
            }
        }
        timeout
    }

    /// Brings every window's animations, layout, cursor, input method and automation log up to
    /// date, then draws the windows that may draw.
    fn frame_work(&mut self) {
        let now = Instant::now();
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for &id in &ids {
            let Some(window) = self.windows.get_mut(&id) else {
                continue;
            };
            // Widgets whose timed animation frame is due animate in this pass.
            if window.ui.tick_wake_at(now) {
                window.dirty = true;
            }
            if window.ui.is_animating() {
                let stalled = window.frame_requested_at.is_some_and(|at| {
                    now.saturating_duration_since(at) >= Duration::from_millis(50)
                });
                if !window.frame_pending || stalled {
                    window.ui.animate_at(now, &mut self.text);
                }
            }
            window.ui.layout(&mut self.text);
            log_named(id, window);
            if window.ui.needs_paint() || (window.ui.is_animating() && !window.frame_pending) {
                window.dirty = true;
            }
        }
        self.sync_cursor();
        self.sync_text_input();
        let mut presented = false;
        for id in ids {
            if self.draw(id) {
                presented = true;
            }
        }
        if presented {
            self.text.end_frame();
        }
    }

    fn draw(&mut self, id: WindowId) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        if !window.dirty || (window.frame_pending && !window.respond) {
            return false;
        }
        let Some(physical) = window.physical_size() else {
            return false;
        };
        if window.target.is_none() {
            match self
                .gpu
                .create_target(window.wl_surface(), window.transparent, physical)
            {
                Ok(target) => window.target = Some(target),
                Err(error) => {
                    log::error!("window {id} cannot draw: {error}");
                    if self.windows.len() == 1 {
                        self.error = Some(error);
                    } else {
                        self.close(id);
                    }
                    return false;
                }
            }
        }
        let Some(target) = window.target.as_mut() else {
            return false;
        };
        let resized = target.size() != physical;
        // While the compositor resizes the window, the swapchain keeps room to grow, and the
        // viewport crops its images to the window.
        let slack = (window.resizing && window.viewport.is_some()).then(|| match window.scale {
            Scale::Integer(scale) => u32::try_from(scale.max(1)).unwrap_or(1),
            Scale::Fractional(_) => 1,
        });
        self.gpu.resize(target, physical, slack);
        let source = target.cropped().then_some(physical);
        let rescaled = apply_scale(window, source);
        let scale = window.scale.factor();
        if (window.frames.spare.scale() - scale).abs() > f32::EPSILON {
            window.frames.spare = Scene::new(scale);
        } else {
            window.frames.spare.clear();
        }
        window.ui.paint(&mut window.frames.spare, &mut self.text);
        let clear = if window.transparent {
            Rgba::TRANSPARENT
        } else {
            window.ui.theme().panel_fill
        };
        // A frame that shows what the window already shows is not drawn, unless it answers a
        // configure or keeps an animation's frame callbacks coming.
        if !window.respond
            && !resized
            && !rescaled
            && !window.ui.is_animating()
            && window.frames.presented == Some(clear)
            && window.frames.spare == window.frames.scene
        {
            window.dirty = false;
            log::trace!("window {id} is unchanged");
            return false;
        }
        std::mem::swap(&mut window.frames.scene, &mut window.frames.spare);
        let surface = window.wl_surface().clone();
        surface.frame(&self.qh, surface.clone());
        let Some(target) = window.target.as_mut() else {
            return false;
        };
        match self.gpu.present(target, &window.frames.scene, clear) {
            Presented::Yes => {
                window.frame_pending = true;
                window.frame_requested_at = Some(Instant::now());
                window.dirty = false;
                window.respond = false;
                window.frames.presented = Some(clear);
                let (width, height) = target.size();
                log::debug!("window {id} presented {width}x{height} at scale {scale}");
                true
            }
            Presented::Retry => {
                window.frames.presented = None;
                self.retry = true;
                false
            }
            Presented::No => {
                window.frames.presented = None;
                window.dirty = false;
                false
            }
        }
    }

    fn sync_cursor(&mut self) {
        for tool in &mut self.seat.tools {
            if let Some(window) = tool.focus().and_then(|id| self.windows.get(&id)) {
                tool.set_cursor(window.ui.cursor());
            }
        }
        let Some(id) = self.seat.pointer_focus else {
            return;
        };
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let cursor = window.ui.cursor();
        window.cursor = cursor;
        if self.seat.cursor == Some(cursor) {
            return;
        }
        let Some(pointer) = &self.seat.pointer else {
            return;
        };
        self.seat.cursor = Some(cursor);
        if let Err(error) = pointer.set_cursor(&self.connection, cursor_icon(cursor)) {
            log::debug!("could not set the cursor: {error}");
        }
    }

    fn sync_text_input(&mut self) {
        let Some(text_input) = &mut self.seat.text_input else {
            return;
        };
        let window = text_input.focus.and_then(|id| self.windows.get(&id));
        let area = window.and_then(|w| w.ui.ime_area());
        let multiline = window.is_some_and(|w| w.ui.ime_multiline());
        if area == text_input.area
            && area.is_some() == text_input.enabled
            && multiline == text_input.multiline
        {
            return;
        }
        let proxy = &text_input.proxy;
        let enabled_changed = area.is_some() != text_input.enabled;
        if enabled_changed {
            text_input.enabled = area.is_some();
            if text_input.enabled {
                proxy.enable();
            } else {
                proxy.disable();
            }
        }
        if text_input.enabled && (enabled_changed || multiline != text_input.multiline) {
            let hint = if multiline {
                zwp_text_input_v3::ContentHint::Multiline
            } else {
                zwp_text_input_v3::ContentHint::None
            };
            proxy.set_content_type(hint, zwp_text_input_v3::ContentPurpose::Normal);
            text_input.multiline = multiline;
        }
        if let Some(area) = area {
            proxy.set_cursor_rectangle(
                round(area.x),
                round(area.y),
                round(area.width),
                round(area.height),
            );
        }
        text_input.area = area;
        proxy.commit();
    }

    /// The input method finished a batch of changes for the window it is attached to.
    fn text_input_done(&mut self) {
        let Some(text_input) = &mut self.seat.text_input else {
            return;
        };
        let (Some(id), preedit, commit) = (
            text_input.focus,
            text_input.preedit.take(),
            text_input.commit.take(),
        ) else {
            return;
        };
        self.input(id, Input::Preedit(preedit.unwrap_or_default()));
        if let Some(commit) = commit {
            self.input(id, Input::Commit(commit));
        }
    }
}

/// Sends a layer surface's settings to the compositor; a commit applies them.
fn configure_layer(layer: &wlr_layer::LayerSurface, settings: &LayerSettings) {
    let (width, height) = (whole(settings.size.width), whole(settings.size.height));
    layer.set_layer(layer_kind(settings.layer));
    layer.set_anchor(wlr_layer::Anchor::from_bits_truncate(u32::from(
        settings.anchor.bits(),
    )));
    layer.set_size(width, height);
    layer.set_exclusive_zone(settings.exclusive_zone);
    let margin = settings.margin;
    layer.set_margin(margin.top, margin.right, margin.bottom, margin.left);
    layer.set_keyboard_interactivity(match settings.keyboard {
        KeyboardInteractivity::None => wlr_layer::KeyboardInteractivity::None,
        KeyboardInteractivity::Exclusive => wlr_layer::KeyboardInteractivity::Exclusive,
        KeyboardInteractivity::OnDemand => wlr_layer::KeyboardInteractivity::OnDemand,
    });
}

/// Carries out `action` on a toplevel. Returns whether a toplevel can.
fn toplevel_action(
    toplevel: &XdgWindow,
    state: &mut WindowState,
    shape: &mut Shape,
    requested: &mut Size,
    size: Option<(u32, u32)>,
    action: WindowAction,
    grab: Option<(&WlSeat, u32)>,
) -> bool {
    let Shape::Toplevel { min_size, max_size } = shape else {
        return false;
    };
    match action {
        WindowAction::Drag => {
            if let Some((seat, serial)) = grab {
                toplevel.move_(seat, serial);
            }
        }
        WindowAction::Resize(edge) => {
            if let Some((seat, serial)) = grab
                && state.resizable
            {
                toplevel.resize(seat, serial, resize_edge(edge));
            }
        }
        WindowAction::Minimize => toplevel.set_minimized(),
        WindowAction::Maximize | WindowAction::Restore | WindowAction::ToggleMaximize => {
            let maximize = match action {
                WindowAction::Maximize => true,
                WindowAction::Restore => false,
                _ => !state.maximized,
            };
            if maximize {
                toplevel.set_maximized();
            } else {
                toplevel.unset_maximized();
            }
        }
        WindowAction::Fullscreen(true) => toplevel.set_fullscreen(None),
        WindowAction::Fullscreen(false) => toplevel.unset_fullscreen(),
        WindowAction::ShowMenu { x, y } => {
            if let Some((seat, serial)) = grab {
                toplevel.show_window_menu(seat, serial, (round(x), round(y)));
            }
        }
        WindowAction::SetMinSize(size) => *min_size = size,
        WindowAction::SetMaxSize(size) => *max_size = size,
        WindowAction::SetSize(size) => *requested = size,
        WindowAction::SetResizable(resizable) => {
            if state.resizable && !resizable && !state.maximized && !state.fullscreen {
                // The window keeps the size it has now.
                if let Some((width, height)) = size {
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "window sizes are small logical sizes"
                    )]
                    let current = Size::new(width as f32, height as f32);
                    *requested = current;
                }
            }
            state.resizable = resizable;
        }
        _ => return false,
    }
    if matches!(
        action,
        WindowAction::SetMinSize(_)
            | WindowAction::SetMaxSize(_)
            | WindowAction::SetSize(_)
            | WindowAction::SetResizable(_)
    ) {
        set_size_limits(toplevel, state.resizable, *requested, *min_size, *max_size);
        toplevel.commit();
    }
    true
}

/// Tells the compositor how far it may resize a toplevel: within `min_size` and `max_size`, or
/// not at all when it is not `resizable`, which pins both limits to `size`.
fn set_size_limits(
    toplevel: &XdgWindow,
    resizable: bool,
    size: Size,
    min_size: Option<Size>,
    max_size: Option<Size>,
) {
    let (min, max) = if resizable {
        (min_size.map(logical_size), max_size.map(logical_size))
    } else {
        let fixed = Some(logical_size(size));
        (fixed, fixed)
    };
    toplevel.set_min_size(min);
    toplevel.set_max_size(max);
}

/// Carries out `action` on a popup. Returns whether a popup can.
fn popup_action(
    popup: &Popup,
    shape: &mut Shape,
    action: WindowAction,
    xdg: &XdgShell,
    token: u64,
) -> bool {
    let Shape::Popup { placement, .. } = shape else {
        return false;
    };
    match action {
        WindowAction::SetSize(size) => placement.size = size,
        WindowAction::Reposition(new) => *placement = new,
        _ => return false,
    }
    reposition(popup, xdg, placement, token);
    true
}

/// Carries out `action` on a layer surface. Returns whether a layer surface can.
fn layer_action(
    layer: &wlr_layer::LayerSurface,
    shape: &mut Shape,
    requested: &mut Size,
    action: WindowAction,
) -> bool {
    let Shape::Layer(settings) = shape else {
        return false;
    };
    match action {
        WindowAction::SetSize(size) => {
            settings.size = size;
            *requested = size;
        }
        WindowAction::SetLayer(value) => settings.layer = value,
        WindowAction::SetAnchor(value) => settings.anchor = value,
        WindowAction::SetExclusiveZone(value) => settings.exclusive_zone = value,
        WindowAction::SetMargin(value) => settings.margin = value,
        WindowAction::SetKeyboardInteractivity(value) => settings.keyboard = value,
        _ => return false,
    }
    configure_layer(layer, settings);
    layer.commit();
    true
}

fn reposition(popup: &Popup, xdg: &XdgShell, placement: &PopupPlacement, token: u64) {
    if popup.xdg_popup().version() < 3 {
        log::warn!("the compositor cannot move popups");
        return;
    }
    let Ok(positioner) = XdgPositioner::new(xdg) else {
        return;
    };
    let (width, height) = logical_size(placement.size);
    positioner.set_size(to_i32(width).max(1), to_i32(height).max(1));
    let rect = placement.anchor_rect;
    positioner.set_anchor_rect(
        round(rect.x),
        round(rect.y),
        round(rect.width).max(1),
        round(rect.height).max(1),
    );
    positioner.set_anchor(anchor(placement.anchor));
    positioner.set_gravity(gravity(placement.gravity));
    positioner.set_offset(round(placement.offset.0), round(placement.offset.1));
    positioner.set_constraint_adjustment(xdg_positioner::ConstraintAdjustment::all());
    popup.reposition(
        &positioner,
        u32::try_from(token % u64::from(u32::MAX)).unwrap_or(0),
    );
}

/// Sends the window's scale, and `source`, the physical size of the part of a larger buffer to
/// show, to the compositor before the frame that uses them, and returns whether they changed.
fn apply_scale<M>(window: &mut Window<M>, source: Option<(u32, u32)>) -> bool {
    let surface = window.role.wl_surface();
    let wanted = match window.scale {
        Scale::Integer(scale) => Applied {
            buffer_scale: scale.max(1),
            destination: None,
            source,
        },
        Scale::Fractional(_) => Applied {
            buffer_scale: 1,
            destination: window.size,
            source,
        },
    };
    let current = window.applied;
    if wanted.buffer_scale != current.buffer_scale && surface.version() >= 3 {
        surface.set_buffer_scale(wanted.buffer_scale);
    }
    if wanted.destination != current.destination
        && let Some(viewport) = &window.viewport
    {
        match wanted.destination {
            Some((width, height)) => viewport.set_destination(to_i32(width), to_i32(height)),
            None => viewport.set_destination(-1, -1),
        }
    }
    if wanted.source != current.source
        && let Some(viewport) = &window.viewport
    {
        match wanted.source {
            Some((width, height)) => {
                let scale = f64::from(wanted.buffer_scale);
                viewport.set_source(
                    0.0,
                    0.0,
                    f64::from(width) / scale,
                    f64::from(height) / scale,
                );
            }
            None => viewport.set_source(-1.0, -1.0, -1.0, -1.0),
        }
    }
    window.applied = wanted;
    wanted != current
}

/// Writes where the window's named elements sit to the automation log when that changed and
/// scrolling and bouncing have settled. Without a logger for that target, it does nothing, so
/// applications that do not log skip the walk over the tree.
fn log_named<M>(id: WindowId, window: &mut Window<M>) {
    if window.ui.is_animating()
        || !log::log_enabled!(target: "thornyui_app::automation", log::Level::Debug)
    {
        return;
    }
    let named = window.ui.named();
    if named == window.logged_named {
        return;
    }
    log::debug!(target: "thornyui_app::automation", "window {id} layout");
    for (name, bounds) in &named {
        log::debug!(
            target: "thornyui_app::automation",
            "window {id} {name} {} {} {} {}",
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height
        );
    }
    window.logged_named = named;
}

const fn layer_kind(layer: Layer) -> wlr_layer::Layer {
    match layer {
        Layer::Background => wlr_layer::Layer::Background,
        Layer::Bottom => wlr_layer::Layer::Bottom,
        Layer::Top => wlr_layer::Layer::Top,
        Layer::Overlay => wlr_layer::Layer::Overlay,
    }
}

const fn anchor(edge: PopupEdge) -> xdg_positioner::Anchor {
    use xdg_positioner::Anchor;
    match edge {
        PopupEdge::Center => Anchor::None,
        PopupEdge::Top => Anchor::Top,
        PopupEdge::Bottom => Anchor::Bottom,
        PopupEdge::Left => Anchor::Left,
        PopupEdge::Right => Anchor::Right,
        PopupEdge::TopLeft => Anchor::TopLeft,
        PopupEdge::TopRight => Anchor::TopRight,
        PopupEdge::BottomLeft => Anchor::BottomLeft,
        PopupEdge::BottomRight => Anchor::BottomRight,
    }
}

const fn gravity(edge: PopupEdge) -> xdg_positioner::Gravity {
    use xdg_positioner::Gravity;
    match edge {
        PopupEdge::Center => Gravity::None,
        PopupEdge::Top => Gravity::Top,
        PopupEdge::Bottom => Gravity::Bottom,
        PopupEdge::Left => Gravity::Left,
        PopupEdge::Right => Gravity::Right,
        PopupEdge::TopLeft => Gravity::TopLeft,
        PopupEdge::TopRight => Gravity::TopRight,
        PopupEdge::BottomLeft => Gravity::BottomLeft,
        PopupEdge::BottomRight => Gravity::BottomRight,
    }
}

const fn resize_edge(edge: ResizeEdge) -> xdg_toplevel::ResizeEdge {
    match edge {
        ResizeEdge::Top => xdg_toplevel::ResizeEdge::Top,
        ResizeEdge::Bottom => xdg_toplevel::ResizeEdge::Bottom,
        ResizeEdge::Left => xdg_toplevel::ResizeEdge::Left,
        ResizeEdge::Right => xdg_toplevel::ResizeEdge::Right,
        ResizeEdge::TopLeft => xdg_toplevel::ResizeEdge::TopLeft,
        ResizeEdge::TopRight => xdg_toplevel::ResizeEdge::TopRight,
        ResizeEdge::BottomLeft => xdg_toplevel::ResizeEdge::BottomLeft,
        ResizeEdge::BottomRight => xdg_toplevel::ResizeEdge::BottomRight,
    }
}

const fn cursor_icon(cursor: Cursor) -> smithay_client_toolkit::seat::pointer::CursorIcon {
    use smithay_client_toolkit::seat::pointer::CursorIcon;
    match cursor {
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
    }
}

/// A logical extent rounded to a whole, non-negative number of pixels.
fn whole(extent: f32) -> u32 {
    if extent.is_finite() && extent > 0.0 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the extent is positive and finite"
        )]
        let value = extent.round().min(f32::from(u16::MAX)) as u32;
        value
    } else {
        0
    }
}

/// A logical size as whole pixels, at least one by one.
fn logical_size(size: Size) -> (u32, u32) {
    (whole(size.width).max(1), whole(size.height).max(1))
}

fn round(value: f32) -> i32 {
    if value.is_finite() {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "logical coordinates are far inside the i32 range"
        )]
        let value = value.round().clamp(-1e6, 1e6) as i32;
        value
    } else {
        0
    }
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}
