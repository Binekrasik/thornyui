//! Retained widgets for ThornyUI: a widget tree with layout, input routing, keyboard focus,
//! physics scrolling, animation, text editing and window decorations, independent of any window
//! system.
//!
//! An application builds a tree of [`Element`]s from its state whenever the state changes. A
//! [`Ui`] gives each element an identity from its place in the tree, so hover, press, focus and
//! per-widget state such as a text caret survive the rebuild. It lays the tree out, paints it into
//! a [`Scene`](thornyui::Scene) and routes [`Input`] to the widgets, which answer with the
//! application's messages.
//!
//! The [`widgets`] module holds the built-in widgets: text labels, buttons, text fields, stacks,
//! scroll views, lists, carousels and the pieces of a title bar. Any type that implements
//! [`Widget`] works next to them.
//!
//! [`widgets::motion`] animates any element's layout changes, entrance, exit and drags, and
//! [`PaintCx::animate`] and [`LayoutCx::animate`] let a widget animate any value it paints or
//! lays out; see [`thornyui::anim`] for the curves and springs.
//!
//! # Hosting a `Ui`
//!
//! A [`Ui`] has no window of its own. Its host, such as `thornyui-app` on Wayland, a compositor
//! or a test, gives it the window's size, scale, [`WindowState`] and input, renders the scene it
//! paints, and carries out what the widgets ask for: messages from [`Ui::take_messages`], window
//! requests from [`Ui::take_window_requests`] and clipboard requests from
//! [`Ui::take_clipboard_requests`]. [`decorate`] wraps the view in a title bar and resize
//! borders when the host draws its own decorations.
//!
//! ```
//! use thornyui::{Scene, TextSystem, Theme, ThemeOptions};
//! use thornyui_widgets::{Input, PointerButton, Size, Ui, WidgetExt, widgets::button};
//!
//! #[derive(Clone, Debug, PartialEq)]
//! enum Message {
//!     Pressed,
//! }
//!
//! let mut text = TextSystem::bundled_only();
//! let mut ui = Ui::new(Theme::new(ThemeOptions::default()));
//! ui.resize(Size::new(200.0, 100.0), 1.0);
//! ui.set_root(button("Press").on_press(Message::Pressed).name("press").into());
//! ui.layout(&mut text);
//!
//! let (_, bounds) = ui.find_named("press").expect("the button is laid out");
//! let (x, y) = (bounds.x + bounds.width / 2.0, bounds.y + bounds.height / 2.0);
//! ui.input(Input::PointerMoved { x, y }, &mut text);
//! for pressed in [true, false] {
//!     ui.input(Input::PointerButton { button: PointerButton::Left, pressed }, &mut text);
//! }
//! assert_eq!(ui.take_messages(), [Message::Pressed]);
//!
//! let mut scene = Scene::new(1.0);
//! ui.paint(&mut scene, &mut text);
//! ```
pub mod event;
pub mod scroll;
pub mod text_edit;
mod ui;
pub mod widgets;
pub mod window;

#[cfg(test)]
mod control_tests;
#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tree_tests;
#[cfg(test)]
mod window_tests;

pub use event::{
    Cursor, Event, Input, Key, KeyCode, KeyEvent, Modifiers, PointerButton, PointerKind,
    ScrollEvent, ScrollSource, ScrollUnit, Stylus, StylusTool, TouchEvent, TouchPhase,
};
pub use scroll::{
    ScrollAlign, ScrollAxes, ScrollPolicy, ScrollRequest, ScrollTarget, ScrollbarVisibility,
};
pub use text_edit::CursorBlink;
pub use thornyui;
pub use ui::{
    Axis, ClipboardRequest, Element, EventCx, LayoutCx, MULTI_CLICK_DISTANCE, MULTI_CLICK_INTERVAL,
    NearPointer, PaintCx, Size, StateView, Status, Ui, Unhandled, Widget, WidgetExt, WidgetId,
};
pub use window::{
    Decorations, Overflow, ResizeEdge, WindowKind, WindowRequest, WindowState, decorate,
};
