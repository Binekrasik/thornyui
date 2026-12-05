//! The application model: state, messages, and per-window views and details.
use crate::{
    Element, Size,
    event::KeyEvent,
    settings::{Icon, WindowId, WindowSettings},
    widgets::title_bar,
    window::{Decorations, WindowAction, WindowState},
};
use std::collections::HashMap;
use thornyui::{Bounds, Theme, ThemeOptions, Transparency};

/// An application with any number of windows.
///
/// The runtime calls [`App::view`] to build each window's widgets. Widgets turn input into
/// messages; [`App::update`] applies each message to the state, and the runtime builds every
/// window's view again. Views and window details are functions of the state and the window's
/// id alone, so each window can show something different while sharing one state.
///
/// [`run`](crate::run) opens the first window as [`WindowId::MAIN`]. [`App::update`] opens and
/// closes more with [`AppContext::open`] and [`AppContext::close`], and the runtime returns once
/// the last window closes or the application calls [`AppContext::exit`].
pub trait App: 'static {
    /// What widgets and events report to [`App::update`].
    type Message: 'static;

    /// Runs once at startup, after the runtime asked for [`WindowId::MAIN`] and before any
    /// input arrives, to open more windows or set up state.
    fn start(&mut self, cx: &mut AppContext) {
        let _ = cx;
    }

    /// Applies `message` to the application's state.
    fn update(&mut self, message: Self::Message, cx: &mut AppContext);

    /// The widgets of `window` for the current state.
    fn view(&self, window: WindowId) -> Element<Self::Message>;

    /// Turns a change to `window`, or input no widget in it handled, into a message.
    fn event(&self, window: WindowId, event: &AppEvent) -> Option<Self::Message> {
        let _ = (window, event);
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

/// A request [`App::update`] makes of the runtime.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    Open(WindowId, WindowSettings),
    Close(WindowId),
    Action(WindowId, WindowAction),
}

/// What [`App::start`] and [`App::update`] can ask of the runtime.
///
/// Requests take effect in order once the update returns.
#[derive(Debug)]
pub struct AppContext {
    exit: bool,
    commands: Vec<Command>,
    next_id: u64,
    source: Option<WindowId>,
    named: HashMap<WindowId, Vec<(String, Bounds)>>,
}

impl AppContext {
    pub(crate) fn new(
        next_id: u64,
        source: Option<WindowId>,
        named: HashMap<WindowId, Vec<(String, Bounds)>>,
    ) -> Self {
        Self {
            exit: false,
            commands: Vec::new(),
            next_id,
            source,
            named,
        }
    }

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

    /// The window whose widget or event produced the message being applied, or `None` in
    /// [`App::start`].
    pub const fn source(&self) -> Option<WindowId> {
        self.source
    }

    /// Where the element named `name` sat in `window` at the last layout, in the window's
    /// logical coordinates; see [`WidgetExt::name`](crate::WidgetExt::name).
    ///
    /// Use it to place a popup next to the widget that opened it:
    ///
    /// ```
    /// # use thornyui_app::{AppContext, PopupPlacement, PopupSettings, Size, WindowId};
    /// fn open_menu(cx: &mut AppContext) -> Option<WindowId> {
    ///     let button = cx.bounds(WindowId::MAIN, "menu")?;
    ///     let placement = PopupPlacement::below(button, Size::new(180.0, 120.0));
    ///     Some(cx.open(PopupSettings::new(WindowId::MAIN, placement)))
    /// }
    /// ```
    pub fn bounds(&self, window: WindowId, name: &str) -> Option<Bounds> {
        self.named
            .get(&window)?
            .iter()
            .find(|(named, _)| named == name)
            .map(|&(_, bounds)| bounds)
    }

    /// Closes every window and returns from [`run`](crate::run) once this update finishes.
    pub fn exit(&mut self) {
        self.exit = true;
    }

    pub(crate) const fn exit_requested(&self) -> bool {
        self.exit
    }

    pub(crate) const fn next_id(&self) -> u64 {
        self.next_id
    }

    pub(crate) fn take_commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.commands)
    }
}

/// A window change or unhandled input, for [`App::event`].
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
    /// The window closed and its id is no longer valid: the application or the user closed it,
    /// the compositor dismissed a popup or removed a layer surface, or the compositor could not
    /// open it.
    Closed,
}
