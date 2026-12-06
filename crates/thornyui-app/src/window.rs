//! Window decorations and what the application may ask of a window.
//!
//! Each window chooses its decorations in [`App::decorations`](crate::App::decorations), which
//! the runtime calls with the window's current [`WindowState`] whenever the state or the view
//! changes. The choice is one of:
//!
//! - [`Decorations::compositor`]: the compositor draws the title bar and borders.
//! - [`Decorations::client`]: the application draws a title bar, either the built-in
//!   [`title_bar`](crate::widgets::title_bar) or any element, plus resize borders.
//! - [`Decorations::frameless`]: no title bar at all, for windows that put their own controls
//!   in the view or need none, with resize borders still at the edges.
//!
//! The title bar is built from ordinary widgets, so a custom one can hold buttons, text fields or
//! any widget. Three pieces give a widget window behavior:
//!
//! - [`drag_area`](crate::widgets::drag_area) moves the window when dragged, maximizes it on a
//!   double click and opens the window menu on a right click.
//! - [`window_button`](crate::widgets::window_button) minimizes, maximizes, restores or closes.
//! - [`EventCx::window_request`](crate::EventCx::window_request) sends any [`WindowRequest`]
//!   from a custom widget, and [`AppContext::window_action`](crate::AppContext::window_action)
//!   sends any [`WindowAction`] from [`App::update`](crate::App::update).
pub use thornyui_widgets::window::*;

use crate::settings::{Anchor, KeyboardInteractivity, Layer, Margin, PopupPlacement};
use thornyui::Bounds;
use thornyui_widgets::Size;

/// A request to the window system about a window, sent with
/// [`AppContext::window_action`](crate::AppContext::window_action).
///
/// The compositor decides whether to honor each one. A kiosk compositor may refuse to move,
/// minimize or restore a window, for example. Requests that do not apply to a window's kind,
/// such as maximizing a popup, are ignored with a warning in the log.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum WindowAction {
    /// Starts moving the window with the pointer. Send it while a pointer button is held.
    Drag,
    /// Starts resizing the window from an edge with the pointer. Send it while a pointer button
    /// is held.
    Resize(ResizeEdge),
    /// Minimizes the window.
    Minimize,
    /// Maximizes the window.
    Maximize,
    /// Returns a maximized window to its floating size.
    Restore,
    /// Maximizes a floating window or restores a maximized one.
    ToggleMaximize,
    /// Enters or leaves fullscreen.
    Fullscreen(bool),
    /// Opens the compositor's window menu at a position in the window.
    ShowMenu {
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
    },
    /// Asks to close the window. [`App::close_requested`](crate::App::close_requested) decides,
    /// as it does when the compositor asks.
    Close,
    /// Lets the user resize a toplevel, or fixes it at its current size. A toplevel that cannot
    /// be resized asks the compositor to keep its size, keeps it where the compositor suggests
    /// another unless the window is maximized, fullscreen or tiled, and its title bar shows no
    /// maximize button or resize borders.
    SetResizable(bool),
    /// Sets a toplevel's smallest logical size, or removes the limit. It takes effect while the
    /// window can be resized.
    SetMinSize(Option<Size>),
    /// Sets a toplevel's largest logical size, or removes the limit. It takes effect while the
    /// window can be resized.
    SetMaxSize(Option<Size>),
    /// Asks for a new logical size: the size a floating toplevel takes when the compositor lets
    /// it choose, a layer surface's size (zero stretches along anchored axes) or a popup's
    /// size.
    SetSize(Size),
    /// Moves a layer surface to another stacking layer.
    SetLayer(Layer),
    /// Anchors a layer surface to other output edges.
    SetAnchor(Anchor),
    /// Changes the band a layer surface keeps clear of ordinary windows.
    SetExclusiveZone(i32),
    /// Changes a layer surface's distances from the output's edges.
    SetMargin(Margin),
    /// Changes whether a layer surface takes keyboard input.
    SetKeyboardInteractivity(KeyboardInteractivity),
    /// Moves a popup to a new placement relative to its parent.
    Reposition(PopupPlacement),
    /// Asks the compositor to raise and focus the window, through `xdg-activation-v1`. The
    /// compositor grants it when the request follows recent input on one of the application's
    /// windows, and may only mark the window as wanting attention otherwise.
    Activate,
    /// Sets the parts of the window that take pointer and touch input, in logical coordinates,
    /// or `None` for all of it. An empty list lets every click through.
    SetInputRegion(Option<Vec<Bounds>>),
    /// Turns the compositor's blur behind a transparent window on or off; see
    /// [`LayerSettings::blur`](crate::LayerSettings::blur).
    SetBlur(bool),
}

impl From<WindowRequest> for WindowAction {
    fn from(request: WindowRequest) -> Self {
        match request {
            WindowRequest::Drag => Self::Drag,
            WindowRequest::Resize(edge) => Self::Resize(edge),
            WindowRequest::Minimize => Self::Minimize,
            WindowRequest::Maximize => Self::Maximize,
            WindowRequest::Restore => Self::Restore,
            WindowRequest::ToggleMaximize => Self::ToggleMaximize,
            WindowRequest::Fullscreen(fullscreen) => Self::Fullscreen(fullscreen),
            WindowRequest::ShowMenu { x, y } => Self::ShowMenu { x, y },
            WindowRequest::Close => Self::Close,
        }
    }
}
