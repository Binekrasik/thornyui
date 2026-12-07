//! The application model: state, messages, and per-window views and details.
use crate::{
    Element, ScrollAlign, Size,
    event::KeyEvent,
    host::{HostWindow, Inbox, Proxy, Tasks, TimerId, Timers},
    output::{Output, OutputEvent},
    settings::{Icon, WindowId, WindowSettings},
    widgets::title_bar,
    window::{Decorations, WindowAction, WindowState},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};
use thornyui::{Bounds, TextSystem, Theme, ThemeOptions, Transparency, anim::Transition};

pub use crate::host::Cancellation;

/// An application with any number of windows.
///
/// The runtime calls [`App::view`] to build each window's widgets. Widgets turn input into
/// messages; [`App::update`] applies each message to the state, and the runtime builds the
/// windows' views again: every window's, or only those the update named with
/// [`AppContext::rebuild`]. Views and window details are functions of the state and the window's
/// id alone, so each window can show something different while sharing one state.
///
/// [`run`](crate::run) opens the first window as [`WindowId::MAIN`]. [`App::update`] opens and
/// closes more with [`AppContext::open`] and [`AppContext::close`], and the runtime returns once
/// the last window closes or the application calls [`AppContext::exit`].
pub trait App: 'static {
    /// What widgets and events report to [`App::update`].
    type Message: 'static;

    /// Runs once at startup, after the runtime asked for [`WindowId::MAIN`] and before any
    /// input arrives, to open more windows, start timers and background tasks, or set up state.
    fn start(&mut self, cx: &mut AppContext<'_, Self::Message>) {
        let _ = cx;
    }

    /// Applies `message` to the application's state.
    fn update(&mut self, message: Self::Message, cx: &mut AppContext<'_, Self::Message>);

    /// The widgets of `window` for the current state.
    fn view(&self, window: WindowId) -> Element<Self::Message>;

    /// Turns a change to `window`, or input no widget in it handled, into a message.
    fn event(&self, window: WindowId, event: &AppEvent) -> Option<Self::Message> {
        let _ = (window, event);
        None
    }

    /// Turns a monitor being connected, changed or disconnected into a message.
    /// [`AppContext::outputs`] lists the monitors connected now.
    fn output_event(&self, event: &OutputEvent) -> Option<Self::Message> {
        let _ = event;
        None
    }

    /// The title of the toplevel `window`.
    fn title(&self, window: WindowId) -> String {
        let _ = window;
        String::from("ThornyUI")
    }

    /// The icon of the toplevel `window`, or `None` to let the compositor find one from the
    /// app ID. The runtime asks again after every update and sends the icon when it changes.
    fn icon(&self, window: WindowId) -> Option<Icon> {
        let _ = window;
        None
    }

    /// How the toplevel `window` is decorated in its current `state`: by the compositor, or by
    /// the application with a title bar of its choosing; see [`crate::window`].
    ///
    /// The runtime asks again whenever the window's state or the application's state changes,
    /// so the decorations may follow either. The default is [`Decorations::adaptive`] with the
    /// standard [`title_bar`]: the application's title bar, none in fullscreen, and the
    /// compositor's decorations on compositors that insist on drawing them. Popups and layer
    /// surfaces are never decorated.
    fn decorations(&self, window: WindowId, state: &WindowState) -> Decorations<Self::Message> {
        let _ = window;
        Decorations::adaptive(state, title_bar())
    }

    /// The theme of `window`. The default is the ThornyUI theme with opaque surfaces.
    fn theme(&self, window: WindowId) -> Theme {
        let _ = window;
        Theme::new(ThemeOptions {
            transparency: Transparency::Opaque,
            ..ThemeOptions::default()
        })
    }

    /// The compositor or user asked to close `window`. Return `false` to keep it open, for
    /// example to ask about unsaved changes first.
    ///
    /// Windows closed with [`AppContext::close`], dismissed popups and layer surfaces the
    /// compositor removes close without asking. Every closed window then reports
    /// [`AppEvent::Closed`].
    fn close_requested(&mut self, window: WindowId) -> bool {
        let _ = window;
        true
    }
}

/// A request [`App::update`] makes of the host, carried out once the update returns.
pub(crate) enum Command {
    Open(WindowId, WindowSettings),
    Close(WindowId),
    Action(WindowId, WindowAction),
    Focus(WindowId, String),
    ClearFocus(WindowId),
    Reveal(WindowId, String),
    ScrollTo(WindowId, String, (Option<f32>, Option<f32>), Transition),
    ScrollIntoView(WindowId, String, ScrollAlign, Transition),
}

/// What [`App::start`] and [`App::update`] can ask of the runtime, and what they can learn from
/// it.
///
/// Requests that change windows take effect in order once the update returns.
pub struct AppContext<'a, M> {
    pub(crate) exit: bool,
    pub(crate) commands: Vec<Command>,
    pub(crate) next_id: u64,
    pub(crate) source: Option<WindowId>,
    /// The windows whose views the update asked to rebuild, or `None` for all of them.
    pub(crate) rebuild: Option<BTreeSet<WindowId>>,
    pub(crate) windows: &'a mut BTreeMap<WindowId, HostWindow<M>>,
    pub(crate) text: &'a mut TextSystem,
    pub(crate) inbox: &'a Arc<Inbox<M>>,
    pub(crate) timers: &'a mut Timers<M>,
    pub(crate) tasks: &'a mut Tasks,
    pub(crate) outputs: &'a [Output],
}

impl<M: 'static> AppContext<'_, M> {
    /// Opens a new window and returns its id, which [`App::view`] and the other per-window
    /// methods receive from then on. The window appears once the compositor configures it.
    pub fn open(&mut self, settings: impl Into<WindowSettings>) -> WindowId {
        let id = WindowId(self.next_id);
        self.next_id += 1;
        self.commands.push(Command::Open(id, settings.into()));
        id
    }

    /// Closes `window` and the popups that belong to it without asking
    /// [`App::close_requested`]. Each closed window reports [`AppEvent::Closed`].
    pub fn close(&mut self, window: WindowId) {
        self.commands.push(Command::Close(window));
    }

    /// Asks the window system to act on `window`, for example to minimize it, enter fullscreen
    /// or move a layer surface to another edge.
    pub fn window_action(&mut self, window: WindowId, action: WindowAction) {
        self.commands.push(Command::Action(window, action));
    }

    /// Rebuilds only `window`'s view after this update, instead of every window's.
    ///
    /// Call it once for each window whose view depends on what the update changed. An update
    /// that never calls it rebuilds every window, which is always correct but costs a view, a
    /// layout and a paint per open window.
    pub fn rebuild(&mut self, window: WindowId) {
        self.rebuild
            .get_or_insert_with(BTreeSet::new)
            .insert(window);
    }

    /// Skips rebuilding any window's view after this update, when the message changed nothing a
    /// view shows.
    ///
    /// Calling [`AppContext::rebuild`] in the same update still rebuilds the named window.
    pub fn skip_rebuild(&mut self) {
        self.rebuild.get_or_insert_with(BTreeSet::new);
    }

    /// Moves keyboard focus in `window` to the element named `name`, as if Tab had reached it,
    /// once this update's views are built. Scroll containers around it scroll it into view.
    pub fn focus(&mut self, window: WindowId, name: impl Into<String>) {
        self.commands.push(Command::Focus(window, name.into()));
    }

    /// Clears keyboard focus in `window` once this update's views are built.
    pub fn clear_focus(&mut self, window: WindowId) {
        self.commands.push(Command::ClearFocus(window));
    }

    /// Scrolls every scroll container around the element named `name` in `window` so it shows,
    /// once this update's views are built.
    pub fn reveal(&mut self, window: WindowId, name: impl Into<String>) {
        self.commands.push(Command::Reveal(window, name.into()));
    }

    /// Scrolls the scroll container named `name` in `window` to the offsets `x` and `y` from the
    /// start of its content with `transition`, once this update's views are built; `None`
    /// leaves an axis where it is. Scrolling by the user takes over from it.
    pub fn scroll_to(
        &mut self,
        window: WindowId,
        name: impl Into<String>,
        (x, y): (Option<f32>, Option<f32>),
        transition: Transition,
    ) {
        self.commands
            .push(Command::ScrollTo(window, name.into(), (x, y), transition));
    }

    /// Scrolls every scroll container around the element named `name` in `window` so it shows
    /// where `align` asks, with `transition`, like CSS `scrollIntoView`, once this update's
    /// views are built.
    pub fn scroll_into_view(
        &mut self,
        window: WindowId,
        name: impl Into<String>,
        align: ScrollAlign,
        transition: Transition,
    ) {
        self.commands.push(Command::ScrollIntoView(
            window,
            name.into(),
            align,
            transition,
        ));
    }

    /// The window whose widget or event produced the message being applied, or `None` in
    /// [`App::start`] and for messages from timers, tasks and [`Proxy`]s.
    pub const fn source(&self) -> Option<WindowId> {
        self.source
    }

    /// Where the element named `name` sits in `window` now, in the window's logical
    /// coordinates; see [`WidgetExt::name`](crate::WidgetExt::name).
    ///
    /// The window is laid out first if anything changed, so this costs a layout of that window
    /// at most, and nothing for other windows.
    ///
    /// Use it to place a popup next to the widget that opened it:
    ///
    /// ```
    /// # use thornyui_app::{AppContext, PopupPlacement, PopupSettings, Size, WindowId};
    /// fn open_menu<M: 'static>(cx: &mut AppContext<'_, M>) -> Option<WindowId> {
    ///     let button = cx.bounds(WindowId::MAIN, "menu")?;
    ///     let placement = PopupPlacement::below(button, Size::new(180.0, 120.0));
    ///     Some(cx.open(PopupSettings::new(WindowId::MAIN, placement)))
    /// }
    /// ```
    pub fn bounds(&mut self, window: WindowId, name: &str) -> Option<Bounds> {
        let window = self.windows.get_mut(&window)?;
        window.ui.layout(self.text);
        window.ui.find_named(name).map(|(_, bounds)| bounds)
    }

    /// The monitors connected now, in the order they appeared.
    pub const fn outputs(&self) -> &[Output] {
        self.outputs
    }

    /// Sends `message` to [`App::update`] once `delay` has passed, unless the timer is
    /// cancelled with [`AppContext::cancel_timer`] first.
    pub fn after(&mut self, delay: Duration, message: M) -> TimerId {
        let mut message = Some(message);
        self.timers
            .add(Instant::now() + delay, None, move || message.take())
    }

    /// Sends the message `make` returns to [`App::update`] every `interval`, starting one
    /// interval from now, until the timer is cancelled with [`AppContext::cancel_timer`].
    /// Intervals shorter than a millisecond count as one millisecond.
    pub fn every(&mut self, interval: Duration, mut make: impl FnMut() -> M + 'static) -> TimerId {
        let interval = interval.max(Duration::from_millis(1));
        self.timers
            .add(Instant::now() + interval, Some(interval), move || {
                Some(make())
            })
    }

    /// Stops the timer `timer`. Stopping a timer that already fired its last message does
    /// nothing.
    pub fn cancel_timer(&mut self, timer: TimerId) {
        self.timers.cancel(timer);
    }

    /// A handle that sends messages to [`App::update`] from any thread, for example from a
    /// network client or a file watcher, waking the event loop.
    pub fn proxy(&self) -> Proxy<M> {
        Proxy::new(self.inbox)
    }

    /// Closes every window and returns from [`run`](crate::run) once this update finishes.
    pub fn exit(&mut self) {
        self.exit = true;
    }
}

impl<M: Send + 'static> AppContext<'_, M> {
    /// Runs `task` on a thread of its own and sends the message it returns to
    /// [`App::update`].
    ///
    /// The host owns the thread: when the application exits it cancels the task's
    /// [`Cancellation`] and waits for the thread to finish, so a long task should check
    /// [`Cancellation::is_cancelled`] now and then and return early. A task that panics sends
    /// nothing, and the panic is logged.
    pub fn spawn(&mut self, task: impl FnOnce(&Cancellation) -> M + Send + 'static) {
        let proxy = Proxy::new(self.inbox);
        self.tasks.spawn(move |cancel| {
            let message = task(cancel);
            if !cancel.is_cancelled() && proxy.send(message).is_err() {
                log::debug!("a task finished after the application stopped listening");
            }
        });
    }
}

/// A window change or unhandled input, for [`App::event`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum AppEvent {
    /// The window's logical size changed, for example after the compositor configured it.
    Resized(Size),
    /// A popup moved to this logical position relative to its parent, after the compositor
    /// placed it.
    Moved {
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
    },
    /// The window moved to a scale of this many physical pixels per logical pixel.
    ScaleChanged(f32),
    /// The window gained or lost keyboard focus.
    Focused(bool),
    /// The window was maximized, or restored from maximized.
    Maximized(bool),
    /// The window entered or left fullscreen.
    Fullscreen(bool),
    /// A key press no widget handled, repeats of a held key included: see [`KeyEvent::repeat`].
    Key(KeyEvent),
    /// Input method text with no widget to take it.
    Text(String),
    /// Files or text were dragged from another application and dropped on the window.
    Dropped(Dropped),
    /// The window closed and its id is no longer valid: the application or the user closed it,
    /// the compositor dismissed a popup or removed a layer surface, or the compositor could not
    /// open it.
    Closed,
}

/// What another application dropped on a window, and where.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Dropped {
    /// Files, as local paths.
    Files {
        /// The dropped files.
        paths: Vec<std::path::PathBuf>,
        /// Horizontal drop position in the window.
        x: f32,
        /// Vertical drop position in the window.
        y: f32,
    },
    /// Plain text.
    Text {
        /// The dropped text.
        text: String,
        /// Horizontal drop position in the window.
        x: f32,
        /// Vertical drop position in the window.
        y: f32,
    },
}
