//! Windows, layout, input and widgets for ThornyUI applications on Wayland.
//!
//! An application implements [`App`]: its state, the messages that change it, and a `view` that
//! builds the window's widgets from the state. [`run`] opens the window, routes pointer and
//! keyboard input to the widgets, feeds their messages to [`App::update`] and redraws with
//! ThornyUI's wgpu renderer when something changes.
//!
//! ```no_run
//! use thornyui_app::{App, AppContext, Element, Settings, hstack, vstack, widgets::{button, text}};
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
//!     fn update(&mut self, message: Message, _cx: &mut AppContext) {
//!         match message {
//!             Message::Increment => self.0 += 1,
//!             Message::Decrement => self.0 -= 1,
//!         }
//!     }
//!
//!     fn view(&self) -> Element<Message> {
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
//!     thornyui_app::run(Counter::default(), Settings::default())
//! }
//! ```
//!
//! The application also decides how each window is decorated. By default it draws its own
//! title bar with the window title and minimize, maximize and close buttons; [`App::decorations`]
//! can change any part of it, replace it with any element, remove it or hand decorations to the
//! compositor. The [`window`] module describes the parts.
//!
//! [`Ui`] is the window-independent core: it lays out, paints and routes [`Input`] without a
//! window, which is how the widgets are tested.
mod app;
pub mod event;
mod runtime;
mod ui;
pub mod widgets;
pub mod window;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod window_tests;

pub use app::{App, AppContext, AppEvent, Settings};
pub use event::{Cursor, Event, Input, Key, KeyEvent, Modifiers, PointerButton};
pub use runtime::{Error, run};
pub use thornyui;
pub use ui::{
    Axis, Element, EventCx, LayoutCx, MULTI_CLICK_DISTANCE, MULTI_CLICK_INTERVAL, PaintCx, Size,
    Status, Ui, Unhandled, Widget, WidgetExt, WidgetId,
};
pub use window::{Decorations, ResizeEdge, WindowAction, WindowState, decorate};
