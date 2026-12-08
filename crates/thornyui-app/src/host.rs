//! Runs an [`App`] without knowing what shows its windows; see [`AppHost`].
use crate::{
    ClipboardRequest, Size, Ui, Unhandled, WidgetExt,
    app::{App, AppContext, AppEvent, Command},
    event::{Input, Key, KeyEvent},
    output::{Output, OutputEvent, OutputId},
    scroll::{ScrollAxes, ScrollPolicy},
    settings::{Icon, WindowId, WindowKind, WindowSettings},
    text_edit::CursorBlink,
    widgets::scroll_view,
    window::{Overflow, WindowAction, WindowState, decorate},
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt,
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use thornyui::{Bounds, Scene, TextSystem, Theme};

/// The most messages a [`Proxy`] queues before [`Proxy::send`] refuses more, so a thread that
/// produces messages faster than the application handles them cannot exhaust memory.
pub const PROXY_CAPACITY: usize = 65_536;

/// How an [`AppHost`] starts.
#[non_exhaustive]
pub struct HostOptions {
    /// The fonts, shaping and glyph caches every window shares.
    pub text: TextSystem,
    /// Whether scroll and bounce animations settle immediately.
    pub reduce_motion: bool,
    /// How text carets blink.
    pub cursor_blink: CursorBlink,
}

impl HostOptions {
    /// Options with `text`, full motion and the default caret blink.
    pub fn new(text: TextSystem) -> Self {
        Self {
            text,
            reduce_motion: false,
            cursor_blink: CursorBlink::default(),
        }
    }
}

/// What the host asks its platform to do, in the order it asks.
#[non_exhaustive]
#[derive(Debug)]
pub enum HostRequest {
    /// Create a surface for the new window `id`. Report its size with [`AppHost::resized`] once
    /// it has one, or [`AppHost::closed`] if it cannot be created.
    Open {
        /// The new window.
        id: WindowId,
        /// What kind of surface it is and how it opens.
        settings: WindowSettings,
        /// The toplevel's first title; empty for other kinds.
        title: String,
        /// Whether the toplevel wants the compositor to draw its decorations.
        compositor_decorated: bool,
    },
    /// Destroy the surface of `WindowId`; the host has already forgotten the window.
    Close(WindowId),
    /// Carry out a window action, such as maximizing or moving a popup.
    Action(WindowId, WindowAction),
    /// Show a new title for the toplevel.
    Title(WindowId, String),
    /// Show a new icon for the toplevel, or none.
    Icon(WindowId, Option<Icon>),
    /// Ask the compositor to draw the toplevel's decorations (`true`) or let the application
    /// draw them (`false`).
    DecorationMode(WindowId, bool),
    /// Copy to or paste from the clipboard or primary selection for a widget in the window.
    Clipboard(WindowId, ClipboardRequest),
    /// The application asked to exit: close every window and stop.
    Exit,
}

/// One window as the host sees it: its widgets and what it last told the platform.
pub(crate) struct HostWindow<M> {
    pub(crate) ui: Ui<M>,
    pub(crate) state: WindowState,
    pub(crate) parent: Option<WindowId>,
    /// Whether a popup grabs the keyboard and closes on Escape.
    pub(crate) grab: bool,
    /// Whether a popup scrolls its view.
    pub(crate) overflow: Overflow,
    pub(crate) icon: Option<Icon>,
    pub(crate) compositor_decorated: bool,
    /// The radius the frame rounds the window's corners to; zero when they are square.
    pub(crate) corner_radius: f32,
    /// Whether the platform reported a size yet.
    pub(crate) sized: bool,
}

/// Messages waiting for the application, from [`Proxy`]s and background tasks.
pub(crate) struct Inbox<M> {
    queue: Mutex<VecDeque<M>>,
    waker: Mutex<Option<Waker>>,
}

/// Wakes the platform's event loop from another thread.
type Waker = Arc<dyn Fn() + Send + Sync>;

impl<M> Inbox<M> {
    fn new() -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            waker: Mutex::new(None),
        }
    }

    fn take(&self) -> VecDeque<M> {
        std::mem::take(&mut *self.queue.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Why [`Proxy::send`] gave a message back.
#[derive(Debug, PartialEq, Eq)]
pub enum SendError<M> {
    /// [`PROXY_CAPACITY`] messages are already waiting.
    Full(M),
    /// The application has stopped.
    Closed(M),
}

impl<M> fmt::Display for SendError<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Full(_) => "the application has too many messages waiting",
            Self::Closed(_) => "the application has stopped",
        })
    }
}

impl<M: fmt::Debug> std::error::Error for SendError<M> {}

/// Sends messages to [`App::update`] from any thread; see [`AppContext::proxy`].
///
/// Cloning a proxy is cheap. A proxy does not keep the application alive: once it stops,
/// [`Proxy::send`] returns [`SendError::Closed`].
pub struct Proxy<M> {
    inbox: Weak<Inbox<M>>,
}

impl<M> Clone for Proxy<M> {
    fn clone(&self) -> Self {
        Self {
            inbox: self.inbox.clone(),
        }
    }
}

impl<M> fmt::Debug for Proxy<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Proxy").finish_non_exhaustive()
    }
}

impl<M> Proxy<M> {
    pub(crate) fn new(inbox: &Arc<Inbox<M>>) -> Self {
        Self {
            inbox: Arc::downgrade(inbox),
        }
    }

    /// Queues `message` for [`App::update`] and wakes the event loop. Does not block.
    ///
    /// # Errors
    /// Gives the message back when the application has stopped or [`PROXY_CAPACITY`] messages
    /// are already waiting.
    pub fn send(&self, message: M) -> Result<(), SendError<M>> {
        let Some(inbox) = self.inbox.upgrade() else {
            return Err(SendError::Closed(message));
        };
        {
            let mut queue = inbox.queue.lock().unwrap_or_else(PoisonError::into_inner);
            if queue.len() >= PROXY_CAPACITY {
                return Err(SendError::Full(message));
            }
            queue.push_back(message);
        }
        let waker = inbox
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(waker) = waker {
            waker();
        }
        Ok(())
    }
}

/// Identifies a timer started with [`AppContext::after`] or [`AppContext::every`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerId(u64);

struct Timer<M> {
    id: TimerId,
    at: Instant,
    repeat: Option<Duration>,
    make: Box<dyn FnMut() -> Option<M>>,
}

/// The application's timers.
pub(crate) struct Timers<M> {
    timers: Vec<Timer<M>>,
    next: u64,
}

impl<M> Timers<M> {
    const fn new() -> Self {
        Self {
            timers: Vec::new(),
            next: 0,
        }
    }

    pub(crate) fn add(
        &mut self,
        at: Instant,
        repeat: Option<Duration>,
        make: impl FnMut() -> Option<M> + 'static,
    ) -> TimerId {
        self.next += 1;
        let id = TimerId(self.next);
        self.timers.push(Timer {
            id,
            at,
            repeat,
            make: Box::new(make),
        });
        id
    }

    pub(crate) fn cancel(&mut self, id: TimerId) {
        self.timers.retain(|timer| timer.id != id);
    }

    fn next_at(&self) -> Option<Instant> {
        self.timers.iter().map(|timer| timer.at).min()
    }

    /// The messages of the timers due at `now`, in order. Repeating timers move on by whole
    /// intervals, so a host that slept through several fires each once.
    fn fire(&mut self, now: Instant) -> Vec<M> {
        let mut due: Vec<(Instant, M)> = Vec::new();
        self.timers.retain_mut(|timer| {
            if timer.at > now {
                return true;
            }
            if let Some(message) = (timer.make)() {
                due.push((timer.at, message));
            }
            match timer.repeat {
                Some(interval) => {
                    while timer.at <= now {
                        timer.at += interval;
                    }
                    true
                }
                None => false,
            }
        });
        due.sort_by_key(|(at, _)| *at);
        due.into_iter().map(|(_, message)| message).collect()
    }
}

/// Tells a background task started with [`AppContext::spawn`] that the application is stopping.
#[derive(Debug, Default)]
pub struct Cancellation(AtomicBool);

impl Cancellation {
    /// Whether the application is stopping, so the task should return.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

struct Task {
    cancel: Arc<Cancellation>,
    thread: JoinHandle<()>,
}

/// The application's background tasks, each on a thread the host joins.
#[derive(Default)]
pub(crate) struct Tasks {
    running: Vec<Task>,
}

impl Tasks {
    pub(crate) fn spawn(&mut self, task: impl FnOnce(&Cancellation) + Send + 'static) {
        let cancel = Arc::new(Cancellation::default());
        let shared = cancel.clone();
        match std::thread::Builder::new()
            .name("thornyui task".to_owned())
            .spawn(move || task(&shared))
        {
            Ok(thread) => self.running.push(Task { cancel, thread }),
            Err(error) => log::error!("could not start a background task: {error}"),
        }
    }

    /// Joins the tasks that have finished, logging the ones that panicked.
    fn reap(&mut self) {
        let (finished, running): (Vec<Task>, Vec<Task>) = std::mem::take(&mut self.running)
            .into_iter()
            .partition(|task| task.thread.is_finished());
        self.running = running;
        for task in finished {
            if task.thread.join().is_err() {
                log::error!("a background task panicked");
            }
        }
    }

    /// Cancels every task and waits for each to finish.
    fn shutdown(&mut self) {
        for task in &self.running {
            task.cancel.0.store(true, Ordering::Release);
        }
        for task in self.running.drain(..) {
            if task.thread.join().is_err() {
                log::error!("a background task panicked");
            }
        }
    }
}

/// An [`AppContext`] borrowing the host's parts apart from the application, so the application
/// can be updated with it.
macro_rules! context {
    ($host:ident, $source:expr) => {
        AppContext {
            exit: false,
            commands: Vec::new(),
            next_id: $host.next_id,
            source: $source,
            rebuild: None,
            windows: &mut $host.windows,
            text: &mut $host.text,
            inbox: &$host.inbox,
            timers: &mut $host.timers,
            tasks: &mut $host.tasks,
            outputs: &$host.outputs,
        }
    };
}

/// Runs an [`App`] for a platform that shows its windows.
///
/// It owns the application, every window's widget tree and the text system. It turns
/// input into messages, applies them, rebuilds the views that changed, runs timers and
/// background tasks, and tells its platform what to do with [`HostRequest`]s. The platform
/// creates and destroys the actual surfaces, feeds input and configuration back, and paints
/// each window's [`Scene`] when the host says it changed.
///
/// [`run`](crate::run) is the platform for Wayland clients. A compositor that wants to show
/// ThornyUI applications in its own process, or a recovery tool that draws straight to a
/// display, drives an `AppHost` itself:
///
/// ```no_run
/// use thornyui::{Scene, TextSystem};
/// use thornyui_app::{App, AppContext, AppHost, Element, HostOptions, HostRequest, Size,
///     ToplevelSettings, WindowId, widgets::text};
///
/// struct Hello;
/// impl App for Hello {
///     type Message = ();
///     fn update(&mut self, _: (), _: &mut AppContext<'_, ()>) {}
///     fn view(&self, _: WindowId) -> Element<()> { text("Hello").into() }
/// }
///
/// let mut host = AppHost::new(Hello, HostOptions::new(TextSystem::bundled_only()));
/// let main = host.start(ToplevelSettings::default());
/// for request in host.take_requests() {
///     if let HostRequest::Open { id, .. } = request {
///         // Create a surface for `id`, then tell the host its size.
///         host.resized(id, Size::new(640.0, 480.0), 1.0);
///     }
/// }
/// let mut scene = Scene::new(1.0);
/// host.paint(main, &mut scene);
/// ```
pub struct AppHost<A: App> {
    app: A,
    windows: BTreeMap<WindowId, HostWindow<A::Message>>,
    text: TextSystem,
    next_id: u64,
    started: bool,
    exit: bool,
    reduce_motion: bool,
    cursor_blink: CursorBlink,
    requests: Vec<HostRequest>,
    inbox: Arc<Inbox<A::Message>>,
    timers: Timers<A::Message>,
    tasks: Tasks,
    outputs: Vec<Output>,
}

impl<A: App> AppHost<A> {
    /// A host for `app` with no windows yet.
    pub fn new(app: A, options: HostOptions) -> Self {
        Self {
            app,
            windows: BTreeMap::new(),
            text: options.text,
            next_id: WindowId::MAIN.0,
            started: false,
            exit: false,
            reduce_motion: options.reduce_motion,
            cursor_blink: options.cursor_blink,
            requests: Vec::new(),
            inbox: Arc::new(Inbox::new()),
            timers: Timers::new(),
            tasks: Tasks::default(),
            outputs: Vec::new(),
        }
    }

    /// Opens `settings` as [`WindowId::MAIN`], then runs [`App::start`]. Returns the main
    /// window's id.
    pub fn start(&mut self, settings: impl Into<WindowSettings>) -> WindowId {
        let main = WindowId(self.next_id);
        self.next_id += 1;
        self.open(main, settings.into());
        let mut cx = context!(self, None);
        self.app.start(&mut cx);
        let (exit, commands, next_id, scope) = finish(cx);
        self.started = true;
        self.after_update(exit, commands, next_id, scope);
        main
    }

    /// Sets the function that wakes the platform's event loop when a [`Proxy`] or a task sends
    /// a message from another thread. The loop then calls [`AppHost::tick`].
    pub fn set_waker(&mut self, waker: impl Fn() + Send + Sync + 'static) {
        *self
            .inbox
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(waker));
    }

    /// A [`Proxy`] that sends messages to the application from any thread.
    pub fn proxy(&self) -> Proxy<A::Message> {
        Proxy::new(&self.inbox)
    }

    /// What the host asks of the platform since the last call, in order.
    pub fn take_requests(&mut self) -> Vec<HostRequest> {
        std::mem::take(&mut self.requests)
    }

    /// Whether the application is done: it asked to exit, or its last window closed.
    pub fn finished(&self) -> bool {
        self.exit || (self.started && self.windows.is_empty())
    }

    /// The application.
    pub const fn app(&self) -> &A {
        &self.app
    }

    /// The text system every window shares.
    pub const fn text(&self) -> &TextSystem {
        &self.text
    }

    /// The open windows, in the order they opened.
    pub fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.windows.keys().copied()
    }

    /// The widget tree of `window`, for the cursor, input method area, automation names and
    /// other things a platform reads from it.
    pub fn ui(&self, window: WindowId) -> Option<&Ui<A::Message>> {
        self.windows.get(&window).map(|window| &window.ui)
    }

    /// The state of `window`.
    pub fn window_state(&self, window: WindowId) -> Option<&WindowState> {
        self.windows.get(&window).map(|window| &window.state)
    }

    /// The theme `window` draws with.
    pub fn theme(&self, window: WindowId) -> Option<&Theme> {
        self.windows.get(&window).map(|window| window.ui.theme())
    }

    /// The radius `window`'s frame rounds its corners to, zero when they are square. A platform
    /// leaves the surface transparent outside them.
    pub fn corner_radius(&self, window: WindowId) -> f32 {
        self.windows
            .get(&window)
            .map_or(0.0, |window| window.corner_radius)
    }

    /// The window `window` belongs to, for popups.
    pub fn parent(&self, window: WindowId) -> Option<WindowId> {
        self.windows.get(&window).and_then(|window| window.parent)
    }

    /// Whether `window` is a popup that grabs the keyboard.
    pub fn grabs(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_some_and(|window| window.grab)
    }

    // Windows.

    fn open(&mut self, id: WindowId, settings: WindowSettings) {
        log::debug!("window {id} opening as {:?}", settings.kind());
        let kind = settings.kind();
        let mut state = WindowState::new(kind);
        let (mut grab, mut overflow, mut compositor_decorated) = (false, Overflow::Clip, false);
        match &settings {
            WindowSettings::Toplevel(toplevel) => {
                state.title = self.app.title(id);
                state.resizable = toplevel.resizable;
                state.transparent = toplevel.transparent;
                compositor_decorated = self.app.decorations(id, &state).is_compositor();
            }
            WindowSettings::Popup(popup) => {
                if !self.windows.contains_key(&popup.parent) {
                    log::warn!(
                        "cannot open a popup on window {}, which is not open",
                        popup.parent
                    );
                    self.app_event(id, &AppEvent::Closed);
                    return;
                }
                grab = popup.grab;
                overflow = popup.overflow;
            }
            _ => {}
        }
        let mut ui = Ui::new(self.app.theme(id));
        ui.set_reduce_motion(self.reduce_motion);
        ui.set_cursor_blink(self.cursor_blink);
        let title = state.title.clone();
        self.windows.insert(
            id,
            HostWindow {
                ui,
                state,
                parent: settings.owner(),
                grab,
                overflow,
                icon: None,
                compositor_decorated,
                corner_radius: 0.0,
                sized: false,
            },
        );
        self.requests.push(HostRequest::Open {
            id,
            settings,
            title,
            compositor_decorated,
        });
        if kind == WindowKind::Toplevel {
            self.sync_icon(id);
        }
        self.rebuild(id);
    }

    /// Closes `id` and the popups that belong to it, children first, then reports each as
    /// closed. The platform gets a [`HostRequest::Close`] for each.
    fn close(&mut self, id: WindowId) {
        if !self.windows.contains_key(&id) {
            return;
        }
        let mut order = Vec::new();
        self.collect_popups(id, &mut order);
        order.push(id);
        for &closing in &order {
            log::debug!("window {closing} closed");
            self.windows.remove(&closing);
            self.requests.push(HostRequest::Close(closing));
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
            .filter(|(_, window)| {
                window.parent == Some(id) && window.state.kind == WindowKind::Popup
            })
            .map(|(&child, _)| child)
            .collect();
        for child in children {
            self.collect_popups(child, order);
            order.push(child);
        }
    }

    /// The platform could not create `window`'s surface, or the compositor removed it: forget
    /// it and its popups and tell the application.
    pub fn closed(&mut self, window: WindowId) {
        self.close(window);
    }

    /// The user or compositor asked to close `window`. The application decides with
    /// [`App::close_requested`].
    pub fn close_requested(&mut self, window: WindowId) {
        if !self.windows.contains_key(&window) {
            return;
        }
        log::debug!("window {window} close requested");
        if self.app.close_requested(window) {
            self.close(window);
        }
    }

    /// Whether `id` is `ancestor` or belongs to it through a chain of parents.
    pub fn descends_from(&self, mut id: WindowId, ancestor: WindowId) -> bool {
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

    /// Applies `messages` from `source`, then rebuilds the windows the update affected and
    /// carries out the application's requests.
    fn deliver(&mut self, source: Option<WindowId>, messages: Vec<A::Message>) {
        if messages.is_empty() {
            return;
        }
        let mut cx = context!(self, source);
        let mut all = false;
        let mut scoped = BTreeSet::new();
        for message in messages {
            cx.rebuild = None;
            self.app.update(message, &mut cx);
            match cx.rebuild.take() {
                Some(windows) => scoped.extend(windows),
                None => all = true,
            }
        }
        cx.rebuild = (!all).then_some(scoped);
        let (exit, commands, next_id, scope) = finish(cx);
        self.after_update(exit, commands, next_id, scope);
    }

    /// Refreshes the windows in `scope`, or every window, then carries out `commands`.
    fn after_update(
        &mut self,
        exit: bool,
        commands: Vec<Command>,
        next_id: u64,
        scope: Option<BTreeSet<WindowId>>,
    ) {
        self.next_id = self.next_id.max(next_id);
        let ids: Vec<WindowId> = match scope {
            Some(scope) => scope.into_iter().collect(),
            None => self.windows.keys().copied().collect(),
        };
        for id in ids {
            self.refresh(id);
        }
        if exit {
            self.exit = true;
            self.requests.push(HostRequest::Exit);
        }
        for command in commands {
            match command {
                Command::Open(id, settings) => self.open(id, settings),
                Command::Close(id) => self.close(id),
                Command::Action(id, action) => self.perform(id, action),
                Command::Focus(id, name) => self.with_ui(id, |ui, text| {
                    if !ui.focus_named(&name, text) {
                        log::warn!("window {id} has no element named {name:?} to focus");
                    }
                }),
                Command::ClearFocus(id) => self.with_ui(id, Ui::clear_focus),
                Command::Reveal(id, name) => self.with_ui(id, |ui, text| {
                    ui.reveal_named(&name, text);
                }),
                Command::ScrollTo(id, name, offsets, transition) => {
                    self.with_ui(id, |ui, text| {
                        if !ui.scroll_to(&name, offsets, &transition, text) {
                            log::debug!("window {id} has no scroll container {name:?} to move");
                        }
                    });
                }
                Command::ScrollIntoView(id, name, align, transition) => {
                    self.with_ui(id, |ui, text| {
                        if !ui.scroll_into_view(&name, align, &transition, text) {
                            log::warn!("window {id} has no element named {name:?} to show");
                        }
                    });
                }
            }
        }
    }

    fn with_ui(&mut self, id: WindowId, f: impl FnOnce(&mut Ui<A::Message>, &mut TextSystem)) {
        if let Some(window) = self.windows.get_mut(&id) {
            f(&mut window.ui, &mut self.text);
            self.settle(id);
        }
    }

    /// Brings `id`'s theme, title, icon and widgets up to date with the application.
    fn refresh(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        window.ui.set_theme(self.app.theme(id));
        if window.state.kind == WindowKind::Toplevel {
            let title = self.app.title(id);
            if title != window.state.title {
                log::debug!("window {id} title {title:?}");
                window.state.title.clone_from(&title);
                self.requests.push(HostRequest::Title(id, title));
            }
            self.sync_icon(id);
        }
        self.rebuild(id);
    }

    fn sync_icon(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let icon = self.app.icon(id);
        if icon != window.icon {
            window.icon.clone_from(&icon);
            self.requests.push(HostRequest::Icon(id, icon));
        }
    }

    /// Builds the tree of `id` from the application's view and, for toplevels, decorations.
    fn rebuild(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let root = match window.state.kind {
            WindowKind::Toplevel => {
                let decorations = self.app.decorations(id, &window.state);
                window.corner_radius = decorations.window_corner_radius(&window.state);
                let compositor = decorations.is_compositor();
                if compositor != window.compositor_decorated {
                    window.compositor_decorated = compositor;
                    log::debug!("window {id} asks the compositor to decorate it: {compositor}");
                    self.requests
                        .push(HostRequest::DecorationMode(id, compositor));
                }
                decorate(decorations, self.app.view(id), &window.state)
            }
            WindowKind::Popup if window.overflow == Overflow::Auto => {
                scroll_view(self.app.view(id).key("thornyui.popup.inner"))
                    .axes(ScrollAxes::Vertical)
                    .policy(ScrollPolicy::OverflowOnly)
                    .key("thornyui.popup")
            }
            WindowKind::Popup => self.app.view(id).key("thornyui.popup"),
            _ => self.app.view(id),
        };
        window.ui.set_window_state(window.state.clone());
        window.ui.set_root(root);
    }

    /// Carries out `action` on `id`: closing goes through the application, the rest to the
    /// platform.
    fn perform(&mut self, id: WindowId, action: WindowAction) {
        log::debug!(target: "thornyui_app::window", "window {id} {action:?}");
        if action == WindowAction::Close {
            self.close_requested(id);
        } else if self.windows.contains_key(&id) {
            self.requests.push(HostRequest::Action(id, action));
        } else {
            log::warn!("{action:?} for window {id}, which is not open");
        }
    }

    /// Applies what the widgets of `id` produced: messages, clipboard requests and window
    /// requests.
    fn settle(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let messages = window.ui.take_messages();
        let requests = window.ui.take_window_requests();
        let clipboard = window.ui.take_clipboard_requests();
        self.deliver(Some(id), messages);
        for request in clipboard {
            self.requests.push(HostRequest::Clipboard(id, request));
        }
        for request in requests {
            self.perform(id, request.into());
        }
    }

    // What the platform reports.

    /// Routes `input` to the widgets of `window`, reports what they did not handle to
    /// [`App::event`] and applies their messages and requests. An unhandled Escape closes a
    /// grabbing popup.
    pub fn input(&mut self, window: WindowId, input: Input) {
        self.input_at(window, input, Instant::now());
    }

    /// [`AppHost::input`] for input that arrived at `now`, keeping click timing and velocity
    /// estimates accurate when the platform coalesces motion events before delivering them.
    pub fn input_at(&mut self, window: WindowId, input: Input, now: Instant) {
        let Some(host_window) = self.windows.get_mut(&window) else {
            return;
        };
        log::trace!("window {window} input {input:?}");
        let escape = matches!(
            &input,
            Input::Key(KeyEvent {
                key: Key::Escape,
                pressed: true,
                repeat: false,
                ..
            })
        );
        let unhandled = host_window.ui.input_at(input, now, &mut self.text);
        let grabs = host_window.grab;
        if let Some(unhandled) = unhandled {
            let event = match unhandled {
                Unhandled::Key(key) => AppEvent::Key(key),
                Unhandled::Text(text) => AppEvent::Text(text),
                _ => return,
            };
            self.app_event(window, &event);
            if escape && grabs {
                // Escape dismisses menus no widget used it for.
                self.close(window);
                return;
            }
        }
        self.settle(window);
    }

    /// Hands `event` about `window` to [`App::event`], for events the platform detects itself,
    /// such as drops.
    pub fn event(&mut self, window: WindowId, event: &AppEvent) {
        if self.windows.contains_key(&window) {
            self.app_event(window, event);
        }
    }

    /// Keyboard focus entered or left `window`.
    pub fn focus(&mut self, window: WindowId, focused: bool) {
        let Some(host_window) = self.windows.get_mut(&window) else {
            return;
        };
        log::debug!("window {window} focused {focused}");
        if host_window.state.focused != focused {
            host_window.state.focused = focused;
            self.rebuild(window);
        }
        self.input(window, Input::WindowFocused(focused));
        self.app_event(window, &AppEvent::Focused(focused));
        self.settle(window);
    }

    /// `window` now has the logical `size` and `scale` physical pixels per logical pixel.
    pub fn resized(&mut self, window: WindowId, size: Size, scale: f32) {
        let Some(host_window) = self.windows.get_mut(&window) else {
            return;
        };
        let (old_size, old_scale) = (host_window.ui.size(), host_window.ui.scale());
        let first = !host_window.sized;
        host_window.sized = true;
        host_window.ui.resize(size, scale);
        let (new_size, new_scale) = (host_window.ui.size(), host_window.ui.scale());
        if first || new_size != old_size {
            log::debug!("window {window} resized to {} {}", size.width, size.height);
            self.app_event(window, &AppEvent::Resized(new_size));
        }
        if !first && (new_scale - old_scale).abs() > f32::EPSILON {
            log::debug!("window {window} scale {new_scale}");
            self.app_event(window, &AppEvent::ScaleChanged(new_scale));
        }
        self.settle(window);
    }

    /// A popup moved to `(x, y)` relative to its parent.
    pub fn moved(&mut self, window: WindowId, x: f32, y: f32) {
        self.event(window, &AppEvent::Moved { x, y });
    }

    /// Changes `window`'s state with `change`, such as after the compositor maximized it or
    /// insisted on drawing its decorations, rebuilds it when the state changed, and reports a
    /// change of maximized or fullscreen to the application.
    pub fn update_state(&mut self, window: WindowId, change: impl FnOnce(&mut WindowState)) {
        let Some(host_window) = self.windows.get_mut(&window) else {
            return;
        };
        let previous = host_window.state.clone();
        change(&mut host_window.state);
        if previous == host_window.state {
            return;
        }
        let state = host_window.state.clone();
        log::debug!(
            "window {window} state: maximized {}, fullscreen {}, compositor decorations {}",
            state.maximized,
            state.fullscreen,
            state.compositor_decorations
        );
        self.rebuild(window);
        if previous.maximized != state.maximized {
            self.app_event(window, &AppEvent::Maximized(state.maximized));
        }
        if previous.fullscreen != state.fullscreen {
            self.app_event(window, &AppEvent::Fullscreen(state.fullscreen));
        }
    }

    /// Applies a new text cursor blink rate to every window, such as one the desktop's settings
    /// reported after startup.
    pub fn set_cursor_blink(&mut self, blink: CursorBlink) {
        self.cursor_blink = blink;
        for window in self.windows.values_mut() {
            window.ui.set_cursor_blink(blink);
        }
    }

    /// A monitor was connected or changed.
    pub fn output_changed(&mut self, output: Output) {
        let event = match self.outputs.iter_mut().find(|known| known.id == output.id) {
            Some(known) if *known == output => return,
            Some(known) => {
                *known = output.clone();
                OutputEvent::Changed(output)
            }
            None => {
                self.outputs.push(output.clone());
                OutputEvent::Added(output)
            }
        };
        self.output_event(&event);
    }

    /// A monitor was disconnected.
    pub fn output_removed(&mut self, output: OutputId) {
        let before = self.outputs.len();
        self.outputs.retain(|known| known.id != output);
        if self.outputs.len() != before {
            self.output_event(&OutputEvent::Removed(output));
        }
    }

    /// The monitors connected now.
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    fn output_event(&mut self, event: &OutputEvent) {
        if let Some(message) = self.app.output_event(event) {
            self.deliver(None, vec![message]);
        }
    }

    // Time.

    /// Delivers messages from [`Proxy`]s and finished tasks, fires due timers and joins
    /// finished tasks. Call it whenever the event loop wakes.
    pub fn tick(&mut self, now: Instant) {
        let inbox = self.inbox.take();
        if !inbox.is_empty() {
            self.deliver(None, inbox.into());
        }
        let due = self.timers.fire(now);
        if !due.is_empty() {
            self.deliver(None, due);
        }
        self.tasks.reap();
    }

    /// Advances `window`'s timed widget wakes to `now`; returns whether it needs a frame.
    pub fn wake(&mut self, window: WindowId, now: Instant) -> bool {
        self.windows
            .get_mut(&window)
            .is_some_and(|window| window.ui.tick_wake_at(now))
    }

    /// Whether a widget in `window` asked for an animation frame.
    pub fn is_animating(&self, window: WindowId) -> bool {
        self.windows
            .get(&window)
            .is_some_and(|window| window.ui.is_animating())
    }

    /// Advances `window`'s animations to `now` and applies what they produced.
    pub fn animate(&mut self, window: WindowId, now: Instant) {
        if let Some(host_window) = self.windows.get_mut(&window) {
            host_window.ui.animate_at(now, &mut self.text);
            self.settle(window);
        }
    }

    /// Lays `window` out if anything changed since its last layout.
    pub fn layout(&mut self, window: WindowId) {
        if let Some(window) = self.windows.get_mut(&window) {
            window.ui.layout(&mut self.text);
        }
    }

    /// Whether `window` shows something new since its last paint.
    pub fn needs_paint(&self, window: WindowId) -> bool {
        self.windows
            .get(&window)
            .is_some_and(|window| window.ui.needs_paint())
    }

    /// Paints `window` into `scene`, laying it out first if needed.
    pub fn paint(&mut self, window: WindowId, scene: &mut Scene) {
        if let Some(window) = self.windows.get_mut(&window) {
            window.ui.paint(scene, &mut self.text);
        }
    }

    /// Ends a frame in which one or more windows were presented, so the text system can drop
    /// what it no longer uses.
    pub fn end_frame(&mut self) {
        self.text.end_frame();
    }

    /// When the host next has work without new input: a timer, a caret blink or a widget's
    /// timed animation frame. Windows that animate every frame are paced by the platform.
    pub fn next_wake(&self, now: Instant) -> Option<Instant> {
        self.windows
            .values()
            .filter_map(|window| window.ui.next_wake_at(now))
            .chain(self.timers.next_at())
            .min()
    }

    /// Where named elements of `window` sit, for automation logs.
    pub fn named(&self, window: WindowId) -> Vec<(String, Bounds)> {
        self.windows
            .get(&window)
            .map(|window| window.ui.named())
            .unwrap_or_default()
    }

    /// Cancels background tasks and waits for them, then forgets every window. Call it before
    /// destroying the platform's surfaces.
    pub fn shutdown(&mut self) {
        self.tasks.shutdown();
        self.timers.timers.clear();
        self.windows.clear();
    }
}

impl<A: App> Drop for AppHost<A> {
    fn drop(&mut self) {
        self.tasks.shutdown();
    }
}

/// What an update left in its context: whether it asked to exit, its commands, the next free
/// window id and the windows to rebuild.
fn finish<M>(cx: AppContext<'_, M>) -> (bool, Vec<Command>, u64, Option<BTreeSet<WindowId>>) {
    (cx.exit, cx.commands, cx.next_id, cx.rebuild)
}

#[cfg(test)]
mod tests {
    use super::{AppHost, HostOptions};
    use crate::{App, AppContext, Element, Size, ToplevelSettings, WindowId, widgets::text};
    use std::{cell::Cell, time::Instant};
    use thornyui::TextSystem;

    enum Message {
        Noop,
        Change,
        OnlyMain,
    }

    struct CounterApp {
        views: Cell<u32>,
    }

    impl App for CounterApp {
        type Message = Message;

        fn update(&mut self, message: Message, cx: &mut AppContext<'_, Message>) {
            match message {
                Message::Noop => cx.skip_rebuild(),
                Message::Change => {}
                Message::OnlyMain => {
                    cx.skip_rebuild();
                    cx.rebuild(WindowId::MAIN);
                }
            }
        }

        fn view(&self, _window: WindowId) -> Element<Message> {
            self.views.set(self.views.get() + 1);
            text("ok").into()
        }
    }

    #[test]
    fn skip_rebuild_avoids_view_and_preserves_batch_rebuilds() {
        let mut host = AppHost::new(
            CounterApp {
                views: Cell::new(0),
            },
            HostOptions::new(TextSystem::bundled_only()),
        );
        let main = host.start(ToplevelSettings::default());
        host.resized(main, Size::new(200.0, 100.0), 1.0);
        let baseline = host.app().views.get();
        let proxy = host.proxy();

        // A single no-op message skips rebuilding.
        assert!(proxy.send(Message::Noop).is_ok());
        host.tick(Instant::now());
        assert_eq!(host.app().views.get(), baseline);

        // A mixed batch where one message updates state still rebuilds.
        assert!(proxy.send(Message::Change).is_ok());
        assert!(proxy.send(Message::Noop).is_ok());
        host.tick(Instant::now());
        assert_eq!(host.app().views.get(), baseline + 1);

        // Calling rebuild(window) after skip_rebuild still rebuilds that window.
        assert!(proxy.send(Message::OnlyMain).is_ok());
        host.tick(Instant::now());
        assert_eq!(host.app().views.get(), baseline + 2);
    }
}
