//! Runs an [`App`] on Wayland: the connection, every window's surface, the event loop and frame
//! presentation.
//!
//! The application itself, every window's widgets and the text system live in an
//! [`AppHost`](crate::AppHost); this module is its Wayland platform. It talks to the compositor
//! through smithay-client-toolkit, turns what the host asks for into toplevels, popups, layer
//! surfaces and lock surfaces, feeds the host input and configuration, and presents what each
//! window paints. All windows share one graphics device, or draw with the CPU when there is
//! none.
//!
//! Frames are drawn on demand. Input or a state change marks a window dirty, and the window draws
//! once its previous frame callback has fired, so a hidden window draws nothing. A configure or a
//! new scale is answered at once instead, because a compositor resizing a window waits for that
//! frame before it sends the next size. On a `Mailbox` GPU swapchain, fresh pointer, touch, stylus
//! or scroll input may also replace a pending buffer at a throttled rate before scanout, cutting
//! cursor-tracking lag while consecutive motion events between draws coalesce into one. A frame
//! that would show what the window already shows is not presented. Animations draw once per frame
//! callback while something on screen moves. A widget that shows nothing new for a while, such as
//! a scrollbar holding still before it fades, asks for a frame at a later time, and the event loop
//! sleeps until then.
//!
//! While the compositor resizes a toplevel interactively, the window's swapchain or shared memory
//! buffers keep room to grow and its viewport crops them to the window, so most sizes skip
//! replacing them. Windows drawn with the CPU redraw only what changed since the frame each
//! buffer holds.
mod desktop;
mod gpu;
mod icon;
mod keyboard;
mod outputs;
mod seat;
mod slack;
mod software;
mod surface;
mod tablet;
mod transfer;
mod wayland;
mod windows;

use crate::{
    Size,
    app::App,
    event::{Input, PointerButton},
    host::{AppHost, HostOptions, HostRequest},
    settings::{WindowId, WindowSettings},
    text_edit::CursorBlink,
};
use gpu::{Gpu, Presented};
use seat::Seat;
use smithay_client_toolkit::{
    activation::ActivationState,
    compositor::CompositorState,
    data_device_manager::DataDeviceManagerState,
    globals::GlobalData,
    output::OutputState,
    primary_selection::PrimarySelectionManagerState,
    reexports::{
        calloop::{self, EventLoop, LoopHandle},
        calloop_wayland_source::WaylandSource,
    },
    registry::RegistryState,
    seat::SeatState,
    session_lock::SessionLockState,
    shell::{wlr_layer::LayerShell, xdg::XdgShell},
    shm::Shm,
};
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    thread::JoinHandle,
    time::{Duration, Instant},
};
use surface::{Scale, Window};
use thornyui::{Rgba, Scene, TextSystem, wgpu};
use wayland_client::{
    ConnectError, Connection, Proxy, QueueHandle, backend::ObjectId, globals::registry_queue_init,
};
use wayland_protocols::{
    ext::background_effect::v1::client::ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
    wp::{
        cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        tablet::zv2::client::zwp_tablet_manager_v2::ZwpTabletManagerV2,
        text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        viewporter::client::wp_viewporter::WpViewporter,
    },
    xdg::toplevel_icon::v1::client::xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1,
};

/// Why the application could not start or keep running.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    /// No Wayland compositor is reachable.
    Connect(ConnectError),
    /// The compositor lacks a protocol the runtime needs, such as `xdg_wm_base`, or the
    /// connection failed while starting.
    Protocol(String),
    /// The event loop failed.
    EventLoop(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(error) => write!(f, "could not connect to a Wayland compositor: {error}"),
            Self::Protocol(error) => {
                write!(f, "the compositor cannot run this application: {error}")
            }
            Self::EventLoop(error) => write!(f, "the event loop failed: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect(error) => Some(error),
            Self::Protocol(_) | Self::EventLoop(_) => None,
        }
    }
}

/// Why the GPU could not draw a window; the runtime then draws it with the CPU.
#[derive(Debug)]
pub(crate) enum GpuError {
    Surface(wgpu::CreateSurfaceError),
    Adapter(wgpu::RequestAdapterError),
    Device(wgpu::RequestDeviceError),
    NoSurfaceFormat,
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(error) => write!(f, "no wgpu surface: {error}"),
            Self::Adapter(error) => write!(f, "no graphics adapter: {error}"),
            Self::Device(error) => write!(f, "no graphics device: {error}"),
            Self::NoSurfaceFormat => f.write_str("the surface supports no texture format"),
        }
    }
}

/// Which fonts the application draws text with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fonts {
    /// The bundled typeface, and the system's fonts for characters it lacks. The system's fonts
    /// are scanned when the first such character is drawn, which takes a moment.
    #[default]
    System,
    /// Only the bundled typeface: text looks the same everywhere and no font files are read,
    /// which suits recovery tools and tests. Characters it lacks draw nothing.
    Bundled,
}

/// What draws the windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Renderer {
    /// The GPU through wgpu (Vulkan, or OpenGL ES where Vulkan has no hardware adapter), falling
    /// back to the CPU when no graphics device works or the device is lost for good.
    #[default]
    Gpu,
    /// The CPU into shared memory buffers. Needs no graphics driver at all.
    Software,
}

/// How [`run_with`] starts the application.
#[non_exhaustive]
#[derive(Clone, Copy, Debug)]
pub struct RunOptions {
    /// Which fonts to use.
    pub fonts: Fonts,
    /// Whether to read desktop preferences, such as the caret blink rate, from the environment,
    /// GTK and KDE settings files and `gsettings`. Off, the defaults apply.
    pub desktop_settings: bool,
    /// Whether animations settle immediately. `None` follows `THORNYUI_REDUCE_MOTION`.
    pub reduce_motion: Option<bool>,
    /// How windows draw.
    pub renderer: Renderer,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            fonts: Fonts::System,
            desktop_settings: true,
            reduce_motion: None,
            renderer: Renderer::Gpu,
        }
    }
}

impl RunOptions {
    /// Options for a self-contained program, such as a recovery tool: bundled fonts only, no
    /// desktop preferences and software rendering, so nothing beyond the binary and the
    /// compositor connection is needed: no font files, no subprocesses and no graphics driver.
    pub fn hermetic() -> Self {
        Self {
            fonts: Fonts::Bundled,
            desktop_settings: false,
            reduce_motion: None,
            renderer: Renderer::Software,
        }
    }
}

/// Opens `settings` as the application's first window, [`WindowId::MAIN`], and runs until the
/// last window closes or the app exits, with the default [`RunOptions`].
///
/// [`App::start`] runs right after the first window is created, so it may open more windows,
/// including popups and layer surfaces that belong to the first one. Call `run` from the main
/// thread.
///
/// Windows draw with Vulkan, or with OpenGL ES where Vulkan has no hardware adapter, and with
/// the CPU when neither works or the graphics device is lost for good. wgpu's `WGPU_BACKEND`
/// and `WGPU_ADAPTER_NAME` environment variables choose the graphics adapter instead. The
/// graphics API's validation layers stay off, in debug builds too, unless `WGPU_VALIDATION=1`
/// turns them on.
///
/// # Errors
/// Returns an error when no compositor or required protocol is available, or the event loop
/// fails.
pub fn run<A: App>(app: A, settings: impl Into<WindowSettings>) -> Result<(), Error> {
    run_with(app, settings, RunOptions::default())
}

/// [`run`] with `options`.
///
/// # Errors
/// Returns an error when no compositor or required protocol is available, or the event loop
/// fails.
pub fn run_with<A: App>(
    app: A,
    settings: impl Into<WindowSettings>,
    options: RunOptions,
) -> Result<(), Error> {
    let connection = Connection::connect_to_env().map_err(Error::Connect)?;
    let (globals, mut queue) = registry_queue_init::<State<A>>(&connection)
        .map_err(|error| Error::Protocol(error.to_string()))?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, State<A>> =
        EventLoop::try_new().map_err(|error| Error::EventLoop(error.to_string()))?;
    let text = match options.fonts {
        Fonts::System => TextSystem::new(),
        Fonts::Bundled => TextSystem::bundled_only(),
    };
    let mut host_options = HostOptions::new(text);
    host_options.reduce_motion = options
        .reduce_motion
        .unwrap_or_else(|| std::env::var_os("THORNYUI_REDUCE_MOTION").is_some());
    let file_blink = options
        .desktop_settings
        .then(desktop::cursor_blink_from_files)
        .flatten();
    if let Some(blink) = file_blink {
        host_options.cursor_blink = blink;
    }
    let mut host = AppHost::new(app, host_options);
    let (ping, ping_source) =
        calloop::ping::make_ping().map_err(|error| Error::EventLoop(error.to_string()))?;
    event_loop
        .handle()
        .insert_source(ping_source, |(), (), _| {})
        .map_err(|error| Error::EventLoop(error.error.to_string()))?;
    host.set_waker(move || ping.ping());
    let mut state = State::new(
        host,
        &connection,
        &globals,
        qh,
        event_loop.handle(),
        options.renderer,
    )?;
    if options.desktop_settings && file_blink.is_none() {
        state.probe_desktop();
    }
    // Learn the seats, outputs and icon sizes before the first window opens.
    queue
        .roundtrip(&mut state)
        .map_err(|error| Error::Protocol(error.to_string()))?;
    WaylandSource::new(connection.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|error| Error::EventLoop(error.error.to_string()))?;
    state.host.start(settings);
    state.apply_requests();
    loop {
        state.host.tick(Instant::now());
        state.apply_requests();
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
    if let Err(error) = connection.flush() {
        log::debug!("could not flush the last requests: {error}");
    }
    state.error.take().map_or(Ok(()), Err)
}

/// The compositor's globals the runtime uses.
struct Globals {
    registry: RegistryState,
    outputs: OutputState,
    compositor: CompositorState,
    xdg: XdgShell,
    layer_shell: Option<LayerShell>,
    session_lock: Option<SessionLockState>,
    shm: Shm,
    seats: SeatState,
    data_device_manager: Option<DataDeviceManagerState>,
    primary_selection: Option<PrimarySelectionManagerState>,
    activation: Option<ActivationState>,
    icons: Option<IconManager>,
    fractional: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    text_input: Option<ZwpTextInputManagerV3>,
    tablet: Option<ZwpTabletManagerV2>,
    cursor_shape: Option<WpCursorShapeManagerV1>,
    background_effect: Option<ExtBackgroundEffectManagerV1>,
}

struct IconManager {
    proxy: XdgToplevelIconManagerV1,
    /// The icon sizes the compositor prefers, after its last `done`.
    sizes: Vec<i32>,
    /// Sizes announced since the last `done`.
    pending: Vec<i32>,
}

/// A coalesced pointer motion waiting to be delivered before the next frame or non-motion event.
#[derive(Clone, Copy)]
struct PendingMotion {
    window: WindowId,
    x: f32,
    y: f32,
    at: Instant,
}

/// A coalesced touch motion for one finger waiting to be delivered.
#[derive(Clone, Copy)]
struct PendingTouch {
    window: WindowId,
    id: i32,
    x: f32,
    y: f32,
    time_ms: u32,
    at: Instant,
}

/// Whether `input` comes from a pointing, touch, stylus or scroll device that benefits from
/// low-latency `Mailbox` buffer replacement while a frame callback is already pending.
const fn is_interactive_input(input: &Input) -> bool {
    matches!(
        input,
        Input::PointerMoved { .. }
            | Input::PointerButton { .. }
            | Input::Scroll { .. }
            | Input::TouchDown { .. }
            | Input::TouchMotion { .. }
            | Input::TouchUp { .. }
            | Input::StylusMoved { .. }
            | Input::StylusDown { .. }
            | Input::StylusUp { .. }
            | Input::StylusButton { .. }
    )
}

pub(crate) struct State<A: App> {
    host: AppHost<A>,
    windows: BTreeMap<WindowId, Window>,
    /// The graphics device, started when the first window draws with the GPU. Applications that
    /// draw with the CPU never start wgpu, so no graphics driver is loaded into the process.
    gpu: Option<Gpu>,
    seats: Vec<Seat>,
    /// The seat whose input arrived last, whose serial grabs, moves and the clipboard use.
    active_seat: Option<usize>,
    globals: Globals,
    surfaces: HashMap<ObjectId, WindowId>,
    qh: QueueHandle<Self>,
    connection: Connection,
    loop_handle: LoopHandle<'static, Self>,
    transfers: transfer::Transfers,
    outputs: outputs::Outputs,
    /// The thread asking `gsettings` for desktop preferences, joined at shutdown.
    probe: Option<JoinHandle<()>>,
    /// The session lock, while the application holds one.
    lock: Option<windows::Lock>,
    /// Latest coalesced pointer motion not yet delivered to the host.
    pending_motion: Option<PendingMotion>,
    /// Latest coalesced touch motions per active finger not yet delivered to the host.
    pending_touch: Vec<PendingTouch>,
    /// Whether every window draws with the CPU.
    software: bool,
    exit: bool,
    /// Whether a frame could not be presented and should be tried again soon.
    retry: bool,
    error: Option<Error>,
}

impl Globals {
    fn bind<A: App>(
        globals: &wayland_client::globals::GlobalList,
        qh: &QueueHandle<State<A>>,
    ) -> Result<Self, Error> {
        let missing = |what: &str, error: &dyn fmt::Display| {
            Error::Protocol(format!("{what} is missing: {error}"))
        };
        let compositor =
            CompositorState::bind(globals, qh).map_err(|error| missing("wl_compositor", &error))?;
        let xdg = XdgShell::bind(globals, qh).map_err(|error| missing("xdg_wm_base", &error))?;
        let shm = Shm::bind(globals, qh).map_err(|error| missing("wl_shm", &error))?;
        let layer_shell = LayerShell::bind(globals, qh).ok();
        let session_lock = globals
            .contents()
            .with_list(|list| {
                list.iter()
                    .any(|global| global.interface == "ext_session_lock_manager_v1")
            })
            .then(|| SessionLockState::new(globals, qh));
        let data_device_manager = DataDeviceManagerState::bind(globals, qh).ok();
        let primary_selection = PrimarySelectionManagerState::bind(globals, qh).ok();
        let activation = ActivationState::bind(globals, qh).ok();
        let icons = globals
            .bind::<XdgToplevelIconManagerV1, _, _>(qh, 1..=1, ())
            .ok()
            .map(|proxy| IconManager {
                proxy,
                sizes: Vec::new(),
                pending: Vec::new(),
            });
        let viewporter = globals.bind::<WpViewporter, _, _>(qh, 1..=1, ()).ok();
        let fractional = viewporter.as_ref().and_then(|_| {
            globals
                .bind::<WpFractionalScaleManagerV1, _, _>(qh, 1..=1, ())
                .ok()
        });
        let text_input = globals
            .bind::<ZwpTextInputManagerV3, _, _>(qh, 1..=1, ())
            .ok();
        let tablet = globals.bind::<ZwpTabletManagerV2, _, _>(qh, 1..=1, ()).ok();
        let cursor_shape = globals
            .bind::<WpCursorShapeManagerV1, _, _>(qh, 1..=1, GlobalData)
            .ok();
        let background_effect = globals
            .bind::<ExtBackgroundEffectManagerV1, _, _>(qh, 1..=1, ())
            .ok();
        log::debug!(
            "protocols: layer shell {}, session lock {}, toplevel icons {}, fractional scale {}, \
             text input {}, data device {}, primary selection {}, activation {}, tablet {}, \
             cursor shape {}, background effect {}",
            layer_shell.is_some(),
            session_lock.is_some(),
            icons.is_some(),
            fractional.is_some(),
            text_input.is_some(),
            data_device_manager.is_some(),
            primary_selection.is_some(),
            activation.is_some(),
            tablet.is_some(),
            cursor_shape.is_some(),
            background_effect.is_some(),
        );
        Ok(Self {
            registry: RegistryState::new(globals),
            outputs: OutputState::new(globals, qh),
            seats: SeatState::new(globals, qh),
            compositor,
            xdg,
            layer_shell,
            session_lock,
            shm,
            data_device_manager,
            primary_selection,
            activation,
            icons,
            fractional,
            viewporter,
            text_input,
            tablet,
            cursor_shape,
            background_effect,
        })
    }
}

impl<A: App> State<A> {
    fn new(
        host: AppHost<A>,
        connection: &Connection,
        globals: &wayland_client::globals::GlobalList,
        qh: QueueHandle<Self>,
        loop_handle: LoopHandle<'static, Self>,
        renderer: Renderer,
    ) -> Result<Self, Error> {
        let globals = Globals::bind(globals, &qh)?;
        Ok(Self {
            host,
            windows: BTreeMap::new(),
            gpu: None,
            seats: Vec::new(),
            active_seat: None,
            globals,
            surfaces: HashMap::new(),
            qh,
            connection: connection.clone(),
            loop_handle,
            transfers: transfer::Transfers::default(),
            outputs: outputs::Outputs::default(),
            probe: None,
            lock: None,
            pending_motion: None,
            pending_touch: Vec::new(),
            software: renderer == Renderer::Software,
            exit: false,
            retry: false,
            error: None,
        })
    }

    /// Asks `gsettings` for the caret blink rate on a thread, since it starts a process and may
    /// wait on D-Bus, and applies the answer when it comes.
    fn probe_desktop(&mut self) {
        let (sender, receiver) = calloop::channel::channel::<CursorBlink>();
        let inserted = self
            .loop_handle
            .insert_source(receiver, |event, (), state| {
                if let calloop::channel::Event::Msg(blink) = event {
                    log::debug!("gsettings caret blink {blink:?}");
                    state.host.set_cursor_blink(blink);
                }
            });
        if let Err(error) = inserted {
            log::debug!("could not wait for gsettings: {}", error.error);
            return;
        }
        self.probe = desktop::spawn_gsettings_probe(sender);
    }

    fn finished(&self) -> bool {
        self.exit || self.error.is_some() || self.host.finished()
    }

    /// Stops background work and closes every window, dropping their wgpu surfaces before their
    /// Wayland surfaces.
    fn shutdown(&mut self) {
        self.host.shutdown();
        let ids: Vec<WindowId> = self.windows.keys().rev().copied().collect();
        for id in ids {
            self.windows.remove(&id);
        }
        self.surfaces.clear();
        self.lock = None;
        self.transfers.cancel_all(&self.loop_handle);
        if let Some(probe) = self.probe.take()
            && probe.join().is_err()
        {
            log::debug!("the gsettings probe panicked");
        }
    }

    fn window_for(
        &self,
        surface: &wayland_client::protocol::wl_surface::WlSurface,
    ) -> Option<WindowId> {
        self.surfaces.get(&surface.id()).copied()
    }

    /// Carries out what the host asked for since the last call, including what doing so made
    /// it ask for next.
    fn apply_requests(&mut self) {
        loop {
            let requests = self.host.take_requests();
            if requests.is_empty() {
                return;
            }
            for request in requests {
                self.apply(request);
            }
        }
    }

    fn apply(&mut self, request: HostRequest) {
        match request {
            HostRequest::Open {
                id,
                settings,
                title,
                compositor_decorated,
            } => {
                if !self.open(id, settings, &title, compositor_decorated) {
                    self.host.closed(id);
                }
            }
            HostRequest::Close(id) => self.close_surface(id),
            HostRequest::Action(id, action) => self.perform(id, action),
            HostRequest::Title(id, title) => self.set_title(id, &title),
            HostRequest::Icon(id, icon) => self.set_icon(id, icon),
            HostRequest::DecorationMode(id, compositor) => self.set_decoration_mode(id, compositor),
            HostRequest::Clipboard(id, request) => self.clipboard(id, request),
            HostRequest::Exit => self.exit = true,
        }
    }

    // Input.

    /// Buffers a pointer motion event so consecutive motions between frames coalesce into one.
    fn queue_pointer_motion(&mut self, id: WindowId, x: f32, y: f32) {
        if self
            .pending_motion
            .is_some_and(|pending| pending.window != id)
        {
            self.flush_pending_motion();
        }
        self.pending_motion = Some(PendingMotion {
            window: id,
            x,
            y,
            at: Instant::now(),
        });
        if let Some(window) = self.windows.get_mut(&id) {
            window.input_dirty = true;
        }
    }

    /// Buffers a touch motion event so consecutive samples for the same finger coalesce.
    fn queue_touch_motion(&mut self, window: WindowId, id: i32, x: f32, y: f32, time_ms: u32) {
        let next = PendingTouch {
            window,
            id,
            x,
            y,
            time_ms,
            at: Instant::now(),
        };
        if let Some(existing) = self
            .pending_touch
            .iter_mut()
            .find(|entry| entry.window == window && entry.id == id)
        {
            *existing = next;
        } else {
            self.pending_touch.push(next);
        }
        if let Some(window) = self.windows.get_mut(&window) {
            window.input_dirty = true;
        }
    }

    /// Drops buffered motion for `id` when its surface closes.
    pub(super) fn drop_pending_motion(&mut self, id: WindowId) {
        if self
            .pending_motion
            .is_some_and(|pending| pending.window == id)
        {
            self.pending_motion = None;
        }
        self.pending_touch.retain(|entry| entry.window != id);
    }

    /// Delivers all buffered pointer and touch motions in order before any non-motion event.
    fn flush_pending_motion(&mut self) {
        if let Some(motion) = self.pending_motion.take() {
            self.host.input_at(
                motion.window,
                Input::PointerMoved {
                    x: motion.x,
                    y: motion.y,
                },
                motion.at,
            );
            self.apply_requests();
        }
        if !self.pending_touch.is_empty() {
            let touches = std::mem::take(&mut self.pending_touch);
            for touch in touches {
                self.host.input_at(
                    touch.window,
                    Input::TouchMotion {
                        id: touch.id,
                        x: touch.x,
                        y: touch.y,
                        time_ms: touch.time_ms,
                    },
                    touch.at,
                );
                self.apply_requests();
            }
        }
    }

    /// Delivers buffered pointer and touch motions belonging to `id` right before it lays out
    /// and draws.
    fn flush_motion_for(&mut self, id: WindowId) {
        if self
            .pending_motion
            .is_some_and(|pending| pending.window == id)
            && let Some(motion) = self.pending_motion.take()
        {
            self.host.input_at(
                motion.window,
                Input::PointerMoved {
                    x: motion.x,
                    y: motion.y,
                },
                motion.at,
            );
            self.apply_requests();
        }
        if self.pending_touch.iter().any(|entry| entry.window == id) {
            let (for_window, rest): (Vec<_>, Vec<_>) = self
                .pending_touch
                .drain(..)
                .partition(|entry| entry.window == id);
            self.pending_touch = rest;
            for touch in for_window {
                self.host.input_at(
                    touch.window,
                    Input::TouchMotion {
                        id: touch.id,
                        x: touch.x,
                        y: touch.y,
                        time_ms: touch.time_ms,
                    },
                    touch.at,
                );
                self.apply_requests();
            }
        }
    }

    /// Routes `input` to the widgets of `id` and carries out what they asked for.
    fn input(&mut self, id: WindowId, input: Input) {
        self.flush_pending_motion();
        if is_interactive_input(&input)
            && let Some(window) = self.windows.get_mut(&id)
        {
            window.input_dirty = true;
        }
        self.host.input(id, input);
        self.apply_requests();
    }

    /// Keyboard focus entered or left `id`.
    fn focus(&mut self, id: WindowId, focused: bool) {
        self.flush_pending_motion();
        self.host.focus(id, focused);
        self.apply_requests();
    }

    /// The compositor or user asked to close `id`.
    fn request_close(&mut self, id: WindowId) {
        self.flush_pending_motion();
        self.host.close_requested(id);
        self.apply_requests();
    }

    /// The window keys typed into `focused` belong to: the newest grabbing popup that belongs
    /// to it, or `focused` itself. Compositors may keep keyboard focus on the toplevel while
    /// its menu holds a grab, and keys are meant for the menu.
    fn key_target(&self, focused: WindowId) -> WindowId {
        self.windows
            .keys()
            .rev()
            .copied()
            .find(|&id| self.host.grabs(id) && self.host.descends_from(id, focused))
            .unwrap_or(focused)
    }

    /// Dismisses grabbing popups outside `id`; returns whether any popup was dismissed.
    fn dismiss_popups_outside(&mut self, id: WindowId) -> bool {
        self.flush_pending_motion();
        let dismissed: Vec<WindowId> = self
            .windows
            .keys()
            .copied()
            .filter(|&popup| self.host.grabs(popup) && !self.host.descends_from(id, popup))
            .collect();
        if dismissed.is_empty() {
            return false;
        }
        for popup in dismissed {
            log::debug!("window {popup} dismissed by a click outside it");
            self.host.closed(popup);
        }
        self.apply_requests();
        true
    }

    /// A pointer button of `seat` went down over `id`. Grabbing popups that `id` does not belong
    /// to close first, and the press only dismisses them.
    fn press(&mut self, seat: usize, id: WindowId, button: PointerButton) {
        if self.dismiss_popups_outside(id) {
            if let Some(seat) = self.seats.get_mut(seat) {
                seat.swallow_release = true;
            }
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

    fn release(&mut self, seat: usize, id: WindowId, button: PointerButton) {
        if self
            .seats
            .get_mut(seat)
            .is_some_and(|seat| std::mem::take(&mut seat.swallow_release))
        {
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

    // Frames.

    fn next_timeout(&self) -> Option<Duration> {
        if self.retry {
            return Some(Duration::from_millis(8));
        }
        let now = Instant::now();
        let mut timeout = self.host.next_wake(now).map(|wake| {
            wake.saturating_duration_since(now)
                .max(Duration::from_millis(1))
        });
        for (&id, window) in &self.windows {
            if self.host.is_animating(id) {
                let want = if window.frame_pending {
                    Duration::from_millis(16)
                } else {
                    Duration::from_millis(1)
                };
                timeout = Some(timeout.map_or(want, |current| current.min(want)));
            }
            if let Some(want) = window.mailbox_refresh_wait(now) {
                timeout = Some(timeout.map_or(want, |current| current.min(want)));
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
            let (can_draw, stalled) = self.windows.get(&id).map_or((false, false), |window| {
                (window.can_draw(now), window.stalled(now))
            });
            if can_draw || stalled {
                self.flush_motion_for(id);
            }
            // Widgets whose timed animation frame is due animate in this pass.
            let woke = self.host.wake(id, now);
            if !can_draw && !stalled {
                if (woke || self.host.needs_paint(id))
                    && let Some(window) = self.windows.get_mut(&id)
                {
                    window.dirty = true;
                }
                continue;
            }
            if self.host.is_animating(id)
                && self
                    .windows
                    .get(&id)
                    .is_some_and(|window| !window.frame_pending || stalled)
            {
                self.host.animate(id, now);
            }
            self.host.layout(id);
            let animating = self.host.is_animating(id);
            let needs_paint = self.host.needs_paint(id);
            let named = log_named_enabled(animating).then(|| self.host.named(id));
            let Some(window) = self.windows.get_mut(&id) else {
                continue;
            };
            if let Some(named) = named {
                log_named(id, window, named);
            }
            if woke || needs_paint || (animating && !window.frame_pending) {
                window.dirty = true;
            } else if !window.dirty {
                // Input arrived but changed nothing paintable, so no Mailbox refresh is needed.
                window.input_dirty = false;
            }
        }
        self.apply_requests();
        self.sync_cursor();
        self.sync_text_input();
        let mut presented = false;
        for id in ids {
            self.sync_opaque_region(id);
            if self.draw(id, now) {
                presented = true;
            }
        }
        if presented {
            self.host.end_frame();
        }
    }

    fn draw(&mut self, id: WindowId, now: Instant) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        let mailbox_refresh = window.mailbox_refresh_ready(now);
        if !window.dirty || (window.frame_pending && !window.respond && !mailbox_refresh) {
            return false;
        }
        let Some(physical) = window.physical_size() else {
            return false;
        };
        let animating = self.host.is_animating(id);
        let scale = window.scale.factor();
        if (window.frames.spare.scale() - scale).abs() > f32::EPSILON {
            window.frames.spare = Scene::new(scale);
        } else {
            window.frames.spare.clear();
        }
        self.host.paint(id, &mut window.frames.spare);
        // A rounded frame paints its own background and leaves the corners clear.
        let clear = if window.transparent || self.host.corner_radius(id) > 0.0 {
            Rgba::TRANSPARENT
        } else {
            self.host
                .theme(id)
                .map_or(Rgba::TRANSPARENT, |theme| theme.panel_fill)
        };
        if self.software {
            return self.draw_software(id, physical, clear, animating);
        }
        let gpu = self.gpu.get_or_insert_with(|| Gpu::new(&self.connection));
        if gpu.is_unusable() {
            return self.draw_software(id, physical, clear, animating);
        }
        if window.target.is_none() {
            // Toplevels blend with what is behind them in case their frame has rounded corners.
            let blends =
                window.transparent || window.role.kind() == crate::settings::WindowKind::Toplevel;
            match gpu.create_target(window.wl_surface(), blends, physical) {
                Ok(target) => window.target = Some(target),
                Err(error) => {
                    log::error!("window {id} cannot draw with the GPU ({error}); using the CPU");
                    gpu.give_up();
                    return self.draw_software(id, physical, clear, animating);
                }
            }
        }
        let slack = resize_slack(window);
        let Some(target) = window.target.as_mut() else {
            return false;
        };
        let resized = target.size() != physical;
        gpu.resize(target, physical, slack);
        let source = target.cropped().then_some(physical);
        let rescaled = windows::apply_scale(window, source);
        // A frame that shows what the window already shows is not drawn, unless it answers a
        // configure or keeps an animation's frame callbacks coming. A Mailbox input refresh
        // already has a frame callback pending, so unchanged scenes skip presenting.
        if !window.respond
            && !resized
            && !rescaled
            && (!animating || mailbox_refresh)
            && window.frames.presented == Some(clear)
            && window.frames.spare == window.frames.scene
        {
            window.dirty = false;
            window.input_dirty = false;
            log::trace!("window {id} is unchanged");
            return false;
        }
        std::mem::swap(&mut window.frames.scene, &mut window.frames.spare);
        if !window.frame_pending {
            let surface = window.wl_surface().clone();
            surface.frame(&self.qh, surface.clone());
        }
        let Some(target) = window.target.as_mut() else {
            return false;
        };
        match gpu.present(target, &window.frames.scene, clear) {
            Presented::Yes => {
                let (width, height) = target.size();
                window.mark_presented(clear, Instant::now());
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
            Presented::Lost => {
                window.frames.presented = None;
                self.retry = true;
                self.recover_gpu();
                false
            }
        }
    }

    /// Draws the frame in `window.frames.spare` with the CPU into a shared memory buffer.
    fn draw_software(
        &mut self,
        id: WindowId,
        physical: (u32, u32),
        clear: Rgba,
        animating: bool,
    ) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        // A window that drew with the GPU before gives up its wgpu surface first.
        window.target = None;
        let resized = window
            .software
            .as_ref()
            .is_none_or(|buffers| buffers.size() != physical);
        if window.software.is_none() {
            log::info!("window {id} draws with the CPU");
        }
        let slack = resize_slack(window);
        if !software::resize(&mut window.software, &self.globals.shm, physical, slack) {
            window.frames.presented = None;
            self.retry = true;
            return false;
        }
        let source = window
            .software
            .as_ref()
            .is_some_and(software::Buffers::cropped)
            .then_some(physical);
        let rescaled = windows::apply_scale(window, source);
        if !window.respond
            && !resized
            && !rescaled
            && !animating
            && window.frames.presented == Some(clear)
            && window.frames.spare == window.frames.scene
        {
            window.dirty = false;
            window.input_dirty = false;
            return false;
        }
        std::mem::swap(&mut window.frames.scene, &mut window.frames.spare);
        let surface = window.wl_surface().clone();
        if !window.frame_pending {
            surface.frame(&self.qh, surface.clone());
        }
        let previous = (window.frames.presented == Some(clear)).then_some(&window.frames.spare);
        let presented = window.software.as_mut().is_some_and(|buffers| {
            software::present(buffers, &surface, &window.frames.scene, previous, clear)
        });
        if !presented {
            window.frames.presented = None;
            self.retry = true;
            return false;
        }
        window.mark_presented(clear, Instant::now());
        let scale = window.scale.factor();
        log::debug!(
            "window {id} presented {}x{} at scale {scale}",
            physical.0,
            physical.1
        );
        true
    }

    /// The graphics device is gone: drop every window's wgpu surface and the device, and let the
    /// next frame of each window start over, with a new device or with the CPU.
    fn recover_gpu(&mut self) {
        log::warn!("the graphics device was lost; starting over");
        for window in self.windows.values_mut() {
            window.target = None;
            window.dirty = true;
            window.respond = true;
        }
        if let Some(gpu) = &mut self.gpu {
            gpu.reset();
        }
    }

    fn sync_cursor(&mut self) {
        for seat in &mut self.seats {
            for tool in &mut seat.tools {
                if let Some(ui) = tool.focus().and_then(|id| self.host.ui(id)) {
                    tool.set_cursor(ui.cursor());
                }
            }
            let Some(ui) = seat.pointer_focus.and_then(|id| self.host.ui(id)) else {
                continue;
            };
            let cursor = ui.cursor();
            if seat.cursor == Some(cursor) {
                continue;
            }
            let Some(pointer) = &seat.pointer else {
                continue;
            };
            seat.cursor = Some(cursor);
            if let Err(error) = pointer.set_cursor(&self.connection, windows::cursor_icon(cursor)) {
                log::debug!("could not set the cursor: {error}");
            }
        }
    }

    fn sync_text_input(&mut self) {
        for seat in &mut self.seats {
            let Some(text_input) = &mut seat.text_input else {
                continue;
            };
            let ui = text_input.focus.and_then(|id| self.host.ui(id));
            let area = ui.and_then(crate::Ui::ime_area);
            let multiline = ui.is_some_and(crate::Ui::ime_multiline);
            text_input.sync(area, multiline);
        }
    }

    /// The input method of `seat` finished a batch of changes for the window it is attached
    /// to.
    fn text_input_done(&mut self, seat: usize) {
        let Some(text_input) = self
            .seats
            .get_mut(seat)
            .and_then(|seat| seat.text_input.as_mut())
        else {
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

    /// Applies a configured logical size to `id`, marks it to answer the configure and tells the
    /// host.
    fn resize(&mut self, id: WindowId, size: (u32, u32)) {
        self.flush_pending_motion();
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let size = (size.0.max(1), size.1.max(1));
        window.dirty = true;
        window.respond = true;
        window.size = Some(size);
        let scale = window.scale.factor();
        #[expect(
            clippy::cast_precision_loss,
            reason = "window sizes are small logical sizes"
        )]
        let logical = Size::new(size.0 as f32, size.1 as f32);
        self.host.resized(id, logical, scale);
        self.apply_requests();
    }

    fn set_scale(&mut self, id: WindowId, scale: Scale) {
        self.flush_pending_motion();
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        if window.scale == scale {
            return;
        }
        window.scale = scale;
        window.dirty = true;
        window.respond = true;
        if window.size.is_some()
            && let Some(size) = self.host.ui(id).map(crate::Ui::size)
        {
            self.host.resized(id, size, scale.factor());
            self.apply_requests();
        }
    }
}

/// The buffer scale to keep room to grow by while the compositor resizes `window`
/// interactively, or `None` when its buffers should match its frames; see [`slack`]. Cropping
/// larger buffers to the window needs a viewport.
fn resize_slack(window: &Window) -> Option<u32> {
    (window.resizing && window.viewport.is_some()).then(|| match window.scale {
        Scale::Integer(scale) => u32::try_from(scale.max(1)).unwrap_or(1),
        Scale::Fractional(_) => 1,
    })
}

/// Whether the automation log wants this frame's named bounds: someone listens and scrolling
/// and bouncing have settled. Without a logger for that target nothing is collected, so
/// applications that do not log skip the walk over the tree.
fn log_named_enabled(animating: bool) -> bool {
    !animating && log::log_enabled!(target: "thornyui_app::automation", log::Level::Debug)
}

/// Writes where the window's named elements sit to the automation log when that changed.
fn log_named(id: WindowId, window: &mut Window, named: Vec<(String, thornyui::Bounds)>) {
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
