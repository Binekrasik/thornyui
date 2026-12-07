//! Windows, layout, input and widgets for ThornyUI applications on Wayland.
//!
//! An application implements [`App`]: its state, the messages that change it, and a `view` that
//! builds each window's widgets from the state. [`run`] opens the first window, routes pointer
//! and keyboard input to the widgets, feeds their messages to [`App::update`] and redraws with
//! ThornyUI's wgpu renderer when something changes.
//!
//! ```no_run
//! use thornyui_app::{
//!     App, AppContext, Element, ToplevelSettings, WindowId, hstack, vstack,
//!     widgets::{button, text},
//! };
//!
//! #[derive(Default)]
//! struct Counter(i32);
//!
//! #[derive(Clone)]
//! enum Message { Increment, Decrement }
//!
//! impl App for Counter {
//!     type Message = Message;
//!
//!     fn update(&mut self, message: Message, _cx: &mut AppContext<'_, Message>) {
//!         match message {
//!             Message::Increment => self.0 += 1,
//!             Message::Decrement => self.0 -= 1,
//!         }
//!     }
//!
//!     fn view(&self, _window: WindowId) -> Element<Message> {
//!         vstack![
//!             text(format!("Count: {}", self.0)).size(20.0),
//!             hstack![
//!                 button("-").on_press(Message::Decrement),
//!                 button("+").on_press(Message::Increment),
//!             ],
//!         ]
//!         .padding(24.0)
//!         .into()
//!     }
//! }
//!
//! fn main() -> Result<(), thornyui_app::Error> {
//!     thornyui_app::run(Counter::default(), ToplevelSettings::default())
//! }
//! ```
//!
//! # Windows
//!
//! An application can have any number of windows, each identified by a [`WindowId`]. The first
//! is [`WindowId::MAIN`]; [`AppContext::open`] opens more from [`App::start`] or
//! [`App::update`]:
//!
//! - [`ToplevelSettings`]: an ordinary window, optionally the dialog of another one.
//! - [`PopupSettings`]: a menu or tooltip placed next to an area of another window, usually a
//!   widget found with [`AppContext::bounds`]. Grabbing popups close on Escape and on clicks
//!   outside them; submenus are popups of popups.
//! - [`LayerSettings`]: a panel, dock, overlay or wallpaper on the wlr layer shell, anchored to
//!   output edges and optionally reserving space that other windows keep clear of.
//!
//! [`App::view`], [`App::title`], [`App::icon`], [`App::theme`] and [`App::decorations`] take the
//! window's id, so each window shows its own widgets, title, icon and colors, while all of them
//! share the application's state. [`App::event`] reports what happens to each window, and
//! [`AppContext::window_action`] asks the compositor to change one: maximize or fullscreen a
//! toplevel, move a popup, or move a layer surface to another edge or layer.
//! [`AppContext::close`] closes a window and its popups, and the runtime returns once the last
//! window closes.
//!
//! # Decorations
//!
//! The application also decides how each window is decorated. By default it draws its own
//! title bar with the window title and minimize, maximize and close buttons; [`App::decorations`]
//! can change any part of it, replace it with any element, remove it or hand decorations to the
//! compositor. The [`window`] module describes the parts.
//!
//! # Widgets
//!
//! The widget tree, its layout and input handling and the built-in widgets come from
//! [`thornyui_widgets`], which works without a window. This crate re-exports them, so an
//! application needs only `thornyui-app`.
mod app;
mod host;
pub mod output;
mod runtime;
pub mod settings;
pub mod window;

pub use app::{App, AppContext, AppEvent, Cancellation, Dropped};
pub use host::{AppHost, HostOptions, HostRequest, PROXY_CAPACITY, Proxy, SendError, TimerId};
pub use output::{Output, OutputEvent, OutputId};
pub use runtime::{Error, Fonts, Renderer, RunOptions, run, run_with};
pub use settings::{
    Anchor, Icon, KeyboardInteractivity, Layer, LayerSettings, Margin, PopupConstraints, PopupEdge,
    PopupPlacement, PopupSettings, ToplevelSettings, WindowId, WindowKind, WindowSettings,
};
pub use thornyui;
pub use thornyui_widgets;
pub use thornyui_widgets::{
    Axis, ClipboardRequest, Cursor, CursorBlink, Element, Event, EventCx, Input, Key, KeyEvent,
    LayoutCx, MULTI_CLICK_DISTANCE, MULTI_CLICK_INTERVAL, Modifiers, PaintCx, PointerButton,
    PointerKind, ScrollAlign, ScrollAxes, ScrollEvent, ScrollPolicy, ScrollRequest, ScrollSource,
    ScrollTarget, ScrollUnit, ScrollbarVisibility, Size, Status, Stylus, StylusTool, Ui, Unhandled,
    Widget, WidgetExt, WidgetId, event, hstack, scroll, text_edit, vstack, widgets,
};
pub use window::{
    Decorations, Overflow, ResizeEdge, WindowAction, WindowRequest, WindowState, decorate,
};
