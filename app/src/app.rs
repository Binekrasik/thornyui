//! The application model: state, messages, a view and window settings.
use crate::{
    event::KeyEvent,
    ui::{Element, Size},
    widgets::title_bar,
    window::{Decorations, WindowAction, WindowState},
};
use thornyui::{Theme, ThemeOptions, Transparency};

/// An application with one window.
///
/// The runtime calls [`App::view`] to build the window's widgets. Widgets turn input into
/// messages; [`App::update`] applies each message to the state, and the runtime builds the view
/// again. The view is a function of the state alone.
pub trait App: 'static {
    /// What widgets and events report to [`App::update`].
    type Message: 'static;

    /// Applies `message` to the application's state.
    fn update(&mut self, message: Self::Message, cx: &mut AppContext);

    /// The window's widgets for the current state.
    fn view(&self) -> Element<Self::Message>;

    /// Turns window changes and input no widget handled into a message.
    fn event(&self, event: &AppEvent) -> Option<Self::Message> {
        let _ = event;
        None
    }

    /// The window title.
    fn title(&self) -> String {
        String::from("ThornyUI")
    }

    /// How the window is decorated in `window`'s state: by the compositor, or by the
    /// application with a title bar of its choosing; see [`crate::window`].
    ///
    /// The runtime asks again whenever the window's state or the application's state changes,
    /// so the decorations may follow either. The default is [`Decorations::adaptive`] with the
    /// standard [`title_bar`]: the application's title bar, none in fullscreen, and the
    /// compositor's decorations on compositors that insist on drawing them.
    fn decorations(&self, window: &WindowState) -> Decorations<Self::Message> {
        Decorations::adaptive(window, title_bar())
    }

    /// The window's theme. The default is the ThornyUI theme with opaque surfaces.
    fn theme(&self) -> Theme {
        Theme::new(ThemeOptions {
            transparency: Transparency::Opaque,
            ..ThemeOptions::default()
        })
    }

    /// The compositor or user asked to close the window. Return `false` to keep it open, for
    /// example to ask about unsaved changes first.
    fn close_requested(&mut self) -> bool {
        true
    }
}

/// What [`App::update`] can ask of the runtime.
#[derive(Debug, Default)]
pub struct AppContext {
    exit: bool,
    actions: Vec<WindowAction>,
}

impl AppContext {
    /// Closes the window and returns from [`run`](crate::run) once this update finishes.
    pub fn exit(&mut self) {
        self.exit = true;
    }

    /// Asks the window system to act on the window once this update finishes, for example to
    /// minimize it or enter fullscreen.
    pub fn window_action(&mut self, action: WindowAction) {
        self.actions.push(action);
    }

    pub(crate) const fn exit_requested(&self) -> bool {
        self.exit
    }

    pub(crate) fn take_window_actions(&mut self) -> Vec<WindowAction> {
        std::mem::take(&mut self.actions)
    }
}

/// A window change or unhandled input, for [`App::event`].
#[derive(Clone, Debug, PartialEq)]
pub enum AppEvent {
    /// The window's logical size changed, for example after the compositor configured it.
    Resized(Size),
    /// The window moved to a scale of this many physical pixels per logical pixel.
    ScaleChanged(f32),
    /// The window gained or lost keyboard focus.
    Focused(bool),
    /// The window was maximized, or restored from maximized.
    Maximized(bool),
    /// The window entered or left fullscreen.
    Fullscreen(bool),
    /// A key press no widget handled.
    Key(KeyEvent),
    /// Input method text with no widget to take it.
    Text(String),
}

/// How the window starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Logical size requested before the compositor decides.
    pub size: Size,
    /// Smallest logical size the window may be resized to.
    pub min_size: Option<Size>,
    /// The Wayland application ID, which should match the application's `.desktop` file name.
    pub app_id: Option<String>,
    /// Whether the user may resize the window.
    pub resizable: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            size: Size::new(800.0, 600.0),
            min_size: None,
            app_id: None,
            resizable: true,
        }
    }
}
