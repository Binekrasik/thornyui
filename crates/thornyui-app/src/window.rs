//! Window decorations: title bars, resize borders and what widgets may ask of the window.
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
//! - [`EventCx::window_action`](crate::EventCx::window_action) and
//!   [`AppContext::window_action`](crate::AppContext::window_action) send any [`WindowAction`]
//!   from a custom widget or from [`App::update`](crate::App::update).
use crate::{
    event::{Cursor, Event, PointerButton},
    scroll::{ScrollAxes, ScrollPolicy, ScrollbarVisibility},
    settings::{Anchor, KeyboardInteractivity, Layer, Margin, PopupPlacement, WindowKind},
    ui::{Element, EventCx, LayoutCx, PaintCx, Size, Status, Widget, WidgetExt},
    widgets::scroll_view,
};
use thornyui::{Bounds, Quad, Rgba};

/// How far the pointer must move with the button held before a press on a drag area becomes a
/// window move, in logical pixels. Shorter presses stay clicks.
pub const DRAG_THRESHOLD: f32 = 4.0;

/// The default width of the resize border inside a client-decorated window's edges.
pub const RESIZE_BORDER: f32 = 4.0;

/// What the application and its widgets know about their window.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is an independent part of the window's state"
)]
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct WindowState {
    /// What kind of surface the window is.
    pub kind: WindowKind,
    /// The window title, as [`App::title`](crate::App::title) returns it. Only toplevels have
    /// one.
    pub title: String,
    /// Whether the window has keyboard focus.
    pub focused: bool,
    /// Whether the window fills its output's work area.
    pub maximized: bool,
    /// Whether the window covers its whole output.
    pub fullscreen: bool,
    /// Whether the user may resize the window, from
    /// [`ToplevelSettings`](crate::ToplevelSettings) or
    /// [`WindowAction::SetResizable`]. Popups and layer surfaces never resize interactively.
    pub resizable: bool,
    /// Whether the compositor insists on drawing decorations even though the application asked
    /// to draw its own. Some compositors always decorate windows; an application that draws its
    /// title bar regardless would show two.
    pub compositor_decorations: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            kind: WindowKind::Toplevel,
            title: String::new(),
            focused: false,
            maximized: false,
            fullscreen: false,
            resizable: true,
            compositor_decorations: false,
        }
    }
}

impl WindowState {
    /// Whether the window floats freely, so its edges can resize it.
    pub const fn is_floating(&self) -> bool {
        !self.maximized && !self.fullscreen
    }

    /// The default state of a window of `kind`.
    pub fn new(kind: WindowKind) -> Self {
        Self {
            kind,
            resizable: kind == WindowKind::Toplevel,
            ..Self::default()
        }
    }
}

/// An edge or corner of a window, for resizing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResizeEdge {
    /// The top edge.
    Top,
    /// The bottom edge.
    Bottom,
    /// The left edge.
    Left,
    /// The right edge.
    Right,
    /// The top left corner.
    TopLeft,
    /// The top right corner.
    TopRight,
    /// The bottom left corner.
    BottomLeft,
    /// The bottom right corner.
    BottomRight,
}

impl ResizeEdge {
    /// Every edge and corner, edges first.
    pub const ALL: [Self; 8] = [
        Self::Top,
        Self::Bottom,
        Self::Left,
        Self::Right,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];
}

/// A request to the window system about a window.
///
/// The compositor decides whether to honor each one. A kiosk compositor may refuse to move,
/// minimize or restore a window, for example. Requests that do not apply to a window's kind,
/// such as maximizing a popup, are ignored with a warning in the log.
#[derive(Clone, Copy, Debug, PartialEq)]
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
}

/// How a window surface handles content taller than its viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Overflow {
    /// Scrolling is off while content fits, and activates automatically when content overflows
    /// vertically beyond the surface bounds.
    #[default]
    Auto,
    /// Never scroll at the surface level; content is clipped to the surface bounds.
    Clip,
}

enum Kind<M> {
    Compositor,
    Client(Option<Element<M>>),
}

/// How a window is decorated; see the [module documentation](self).
pub struct Decorations<M> {
    kind: Kind<M>,
    resize_border: f32,
    outline: bool,
    overflow: Overflow,
}

impl<M: 'static> Decorations<M> {
    /// The compositor draws the title bar and borders. Compositors without server-side
    /// decorations draw none, so prefer [`Decorations::adaptive`] unless the application knows
    /// its compositor.
    pub const fn compositor() -> Self {
        Self {
            kind: Kind::Compositor,
            resize_border: 0.0,
            outline: false,
            overflow: Overflow::Auto,
        }
    }

    /// The application draws `title_bar` across the top of the window, above the view.
    ///
    /// `title_bar` is usually a [`title_bar`](crate::widgets::title_bar), but any element works.
    /// Wrap the parts that should move the window in a [`drag_area`](crate::widgets::drag_area).
    /// The frame names the title bar `title-bar` for automation unless it already has a name.
    pub fn client(title_bar: impl Into<Element<M>>) -> Self {
        Self {
            kind: Kind::Client(Some(title_bar.into())),
            resize_border: RESIZE_BORDER,
            outline: true,
            overflow: Overflow::Auto,
        }
    }

    /// The application draws no title bar. The view fills the window and the edges still resize
    /// it; set [`resize_border`](Self::resize_border) to zero to turn that off.
    pub const fn frameless() -> Self {
        Self {
            kind: Kind::Client(None),
            resize_border: RESIZE_BORDER,
            outline: true,
            overflow: Overflow::Auto,
        }
    }

    /// The built-in policy: `title_bar` drawn by the application, no title bar in fullscreen, and
    /// the compositor's decorations when it insists on drawing them.
    ///
    /// This is what [`App::decorations`](crate::App::decorations) returns by default with the
    /// standard [`title_bar`](crate::widgets::title_bar).
    pub fn adaptive(window: &WindowState, title_bar: impl Into<Element<M>>) -> Self {
        if window.compositor_decorations {
            Self::compositor()
        } else if window.fullscreen {
            Self::frameless()
        } else {
            Self::client(title_bar)
        }
    }

    /// The width of the band inside the window's edges that resizes a floating window. It does
    /// nothing with compositor decorations, which bring their own borders.
    #[must_use]
    pub fn resize_border(mut self, width: f32) -> Self {
        self.resize_border = if width.is_finite() {
            width.max(0.0)
        } else {
            0.0
        };
        self
    }

    /// Whether a floating client-decorated window draws a fine outline around its edge, which
    /// sets it apart from windows behind it. On by default.
    #[must_use]
    pub const fn outline(mut self, outline: bool) -> Self {
        self.outline = outline;
        self
    }

    /// How the window surface handles content taller than its viewport. Defaults to
    /// [`Overflow::Auto`], which keeps scrolling off while content fits and enables it on
    /// overflow.
    #[must_use]
    pub const fn overflow(mut self, overflow: Overflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Whether the compositor draws the decorations.
    pub const fn is_compositor(&self) -> bool {
        matches!(self.kind, Kind::Compositor)
    }

    /// Whether the application draws a title bar.
    pub const fn has_title_bar(&self) -> bool {
        matches!(self.kind, Kind::Client(Some(_)))
    }
}

/// Puts `content` inside the window frame `decorations` describes, for a window in `window`'s
/// state.
///
/// The runtime does this with [`App::view`](crate::App::view) and
/// [`App::decorations`](crate::App::decorations); call it directly to drive a [`Ui`](crate::Ui)
/// the same way without a window. The content keeps its identity, and so its focus and widget
/// state, when the decorations change.
pub fn decorate<M: 'static>(
    decorations: Decorations<M>,
    content: Element<M>,
    window: &WindowState,
) -> Element<M> {
    let mut children = Vec::new();
    let mut title_bar = false;
    let client = matches!(decorations.kind, Kind::Client(_));
    if let Kind::Client(Some(mut bar)) = decorations.kind {
        if !bar.has_name() {
            bar = bar.name("title-bar");
        }
        children.push(bar.key("thornyui.title-bar"));
        title_bar = true;
    }
    let body = match decorations.overflow {
        Overflow::Auto => scroll_view(content.key("thornyui.content.inner"))
            .axes(ScrollAxes::Vertical)
            .policy(ScrollPolicy::OverflowOnly)
            .scrollbars(ScrollbarVisibility::Auto)
            .key("thornyui.content"),
        Overflow::Clip => content.key("thornyui.content"),
    };
    children.push(body);
    let border = decorations.resize_border;
    let handles = client && border > 0.0 && window.resizable && window.is_floating();
    let edges = if handles {
        ResizeEdge::ALL.to_vec()
    } else {
        Vec::new()
    };
    children.extend(
        edges
            .iter()
            .map(|&edge| Element::new(ResizeHandle { edge }).key(("thornyui.resize", edge))),
    );
    Element::new(Frame {
        children,
        title_bar,
        edges,
        border,
        outline: client && decorations.outline && window.is_floating(),
    })
}

/// The window's root: the title bar, the content and the resize handles over both.
struct Frame<M> {
    children: Vec<Element<M>>,
    title_bar: bool,
    /// The edges of the resize handles that follow the content in `children`.
    edges: Vec<ResizeEdge>,
    border: f32,
    outline: bool,
}

impl<M> Widget<M> for Frame<M> {
    fn children(&self) -> &[Element<M>] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.children
    }

    fn measure(&mut self, _cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let finite = |extent: f32| if extent.is_finite() { extent } else { 0.0 };
        Size::new(finite(available.width), finite(available.height))
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        let mut top = bounds.y;
        let mut index = 0;
        if self.title_bar {
            let bar = &mut self.children[0];
            let height = bar
                .measure(cx, Size::new(bounds.width, bounds.height))
                .height
                .min(bounds.height)
                .max(0.0);
            bar.arrange(cx, Bounds::new(bounds.x, top, bounds.width, height));
            top += height;
            index = 1;
        }
        let content = &mut self.children[index];
        let size = Size::new(bounds.width, (bounds.bottom() - top).max(0.0));
        content.measure(cx, size);
        content.arrange(cx, Bounds::new(bounds.x, top, size.width, size.height));
        let (border, corner) = (self.border, self.border * 2.5);
        for (handle, &edge) in self.children[index + 1..].iter_mut().zip(&self.edges) {
            handle.measure(cx, Size::ZERO);
            handle.arrange(cx, edge_bounds(bounds, edge, border, corner));
        }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        for child in &self.children {
            child.paint(cx);
        }
        if self.outline {
            let outline = cx.theme().outline;
            let bounds = cx.bounds();
            cx.scene()
                .quad(Quad::filled(bounds, Rgba::TRANSPARENT).border(1.0, outline));
        }
    }
}

/// Where the handle for `edge` sits in a window at `bounds`.
fn edge_bounds(bounds: Bounds, edge: ResizeEdge, border: f32, corner: f32) -> Bounds {
    let (left, top, right, bottom) = (bounds.x, bounds.y, bounds.right(), bounds.bottom());
    let corner_w = corner.min(bounds.width / 2.0);
    let corner_h = corner.min(bounds.height / 2.0);
    let inner_w = (bounds.width - 2.0 * corner_w).max(0.0);
    let inner_h = (bounds.height - 2.0 * corner_h).max(0.0);
    match edge {
        ResizeEdge::Top => Bounds::new(left + corner_w, top, inner_w, border),
        ResizeEdge::Bottom => Bounds::new(left + corner_w, bottom - border, inner_w, border),
        ResizeEdge::Left => Bounds::new(left, top + corner_h, border, inner_h),
        ResizeEdge::Right => Bounds::new(right - border, top + corner_h, border, inner_h),
        ResizeEdge::TopLeft => Bounds::new(left, top, corner_w, corner_h),
        ResizeEdge::TopRight => Bounds::new(right - corner_w, top, corner_w, corner_h),
        ResizeEdge::BottomLeft => Bounds::new(left, bottom - corner_h, corner_w, corner_h),
        ResizeEdge::BottomRight => {
            Bounds::new(right - corner_w, bottom - corner_h, corner_w, corner_h)
        }
    }
}

/// An invisible band along a window edge that resizes the window when pressed. Corner handles
/// are squares a little larger than the border, so corners are easy to hit.
struct ResizeHandle {
    edge: ResizeEdge,
}

impl<M> Widget<M> for ResizeHandle {
    fn measure(&mut self, _cx: &mut LayoutCx<'_>, _available: Size) -> Size {
        Size::ZERO
    }

    fn paint(&self, _cx: &mut PaintCx<'_>) {}

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        match event {
            Event::PointerPressed {
                button: PointerButton::Left,
                ..
            } => {
                if cx.window().resizable && cx.window().is_floating() {
                    cx.window_action(WindowAction::Resize(self.edge));
                }
                Status::Handled
            }
            Event::PointerReleased { .. } => Status::Handled,
            _ => Status::Ignored,
        }
    }

    fn interactive(&self) -> bool {
        true
    }

    fn retains_focus(&self) -> bool {
        true
    }

    fn cursor(&self) -> Cursor {
        Cursor::Resize(self.edge)
    }
}

/// What a drag area remembers between events.
#[derive(Clone, Copy, Debug, Default)]
struct DragState {
    /// Where the primary button went down, until the press becomes a move or ends.
    press: Option<(f32, f32)>,
}

/// The behavior of a window drag area: a drag moves the window, a double click toggles
/// maximization and a secondary click opens the window menu.
pub(crate) fn drag_event<M>(cx: &mut EventCx<'_, M>, event: &Event) -> Status {
    match *event {
        Event::PointerPressed {
            x,
            y,
            button: PointerButton::Left,
            clicks,
        } => {
            if clicks % 2 == 0 {
                cx.state_mut::<DragState>().press = None;
                if cx.window().resizable && !cx.window().fullscreen {
                    cx.window_action(WindowAction::ToggleMaximize);
                }
            } else {
                cx.state_mut::<DragState>().press = Some((x, y));
            }
            Status::Handled
        }
        Event::PointerPressed {
            x,
            y,
            button: PointerButton::Right,
            ..
        } => {
            cx.window_action(WindowAction::ShowMenu { x, y });
            Status::Handled
        }
        Event::PointerMoved { x, y } => {
            let state = cx.state_mut::<DragState>();
            let Some((start_x, start_y)) = state.press else {
                return Status::Ignored;
            };
            if (x - start_x).hypot(y - start_y) >= DRAG_THRESHOLD {
                state.press = None;
                cx.window_action(WindowAction::Drag);
            }
            Status::Handled
        }
        Event::PointerReleased { .. } | Event::PointerCancelled => {
            cx.state_mut::<DragState>().press = None;
            Status::Handled
        }
        _ => Status::Ignored,
    }
}
