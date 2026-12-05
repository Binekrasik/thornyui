//! The retained widget tree: identity, layout, painting and input routing.
//!
//! An application's `view` builds a fresh tree of [`Element`]s whenever its state changes.
//! [`Ui`] gives each element an identity from its position in the tree, or from an explicit
//! [`Element::key`], so hover, press, focus and per-widget state such as a text caret survive the
//! rebuild. State whose element disappears is dropped.
use crate::{
    event::{
        Cursor, Event, Input, Key, KeyEvent, Modifiers, PointerButton, PointerKind, ScrollEvent,
        ScrollSource, ScrollUnit, Stylus,
    },
    text_edit::CursorBlink,
    window::{WindowRequest, WindowState},
};
use std::{
    any::Any,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};
use thornyui::{Bounds, Glyphs, Scene, TextSystem, Theme, controls::ControlState};

/// The longest gap between two presses that still counts them as one multiple click.
pub const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(500);

/// How far apart, in logical pixels, two presses of a multiple click may be.
pub const MULTI_CLICK_DISTANCE: f32 = 4.0;

/// How far apart, in logical pixels, two touch taps of a multiple tap may be.
const MULTI_CLICK_DISTANCE_TOUCH: f32 = 16.0;

/// How far apart, in logical pixels, two stylus taps of a multiple tap may be.
const MULTI_CLICK_DISTANCE_STYLUS: f32 = 8.0;

/// How far a touch finger must move before a press becomes a drag-scroll.
const TOUCH_SLOP: f32 = 8.0;

/// How far the stylus tip must move before a press becomes a drag-scroll. A tip is more precise
/// than a finger, so it starts dragging sooner.
const STYLUS_SLOP: f32 = 6.0;

/// How long a wheel scroll gesture stays latched to one scroller without new ticks.
const SCROLL_LATCH_TIMEOUT: Duration = Duration::from_millis(300);

/// How far the pointer may move before breaking a scroll latch.
const SCROLL_LATCH_MOVE_LIMIT: f32 = 8.0;

/// A clipboard operation requested by a widget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardRequest {
    /// Place `text` on the system clipboard.
    Copy(String),
    /// Read the system clipboard and deliver it as [`Input::Paste`] for this widget.
    Paste(WidgetId),
}

/// A width and height in logical pixels. Either may be infinite in a size proposal.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    /// Horizontal extent.
    pub width: f32,
    /// Vertical extent.
    pub height: f32,
}

impl Size {
    /// No extent.
    pub const ZERO: Self = Self::new(0.0, 0.0);
    /// No limit in either direction.
    pub const UNBOUNDED: Self = Self::new(f32::INFINITY, f32::INFINITY);

    /// A size from its extents.
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// A layout direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Left to right.
    Horizontal,
    /// Top to bottom.
    Vertical,
}

impl Axis {
    /// The other axis.
    #[must_use]
    pub const fn cross(self) -> Self {
        match self {
            Self::Horizontal => Self::Vertical,
            Self::Vertical => Self::Horizontal,
        }
    }

    /// The extent of `size` along this axis.
    pub const fn of(self, size: Size) -> f32 {
        match self {
            Self::Horizontal => size.width,
            Self::Vertical => size.height,
        }
    }

    /// A size with `main` along this axis and `cross` along the other.
    pub const fn size(self, main: f32, cross: f32) -> Size {
        match self {
            Self::Horizontal => Size::new(main, cross),
            Self::Vertical => Size::new(cross, main),
        }
    }

    /// The start edge of `bounds` along this axis.
    pub const fn start(self, bounds: Bounds) -> f32 {
        match self {
            Self::Horizontal => bounds.x,
            Self::Vertical => bounds.y,
        }
    }

    /// Bounds placed at `main` and `cross` with the extents `size`, in this axis's terms.
    pub const fn bounds(self, main: f32, cross: f32, size: Size) -> Bounds {
        match self {
            Self::Horizontal => Bounds::new(main, cross, size.width, size.height),
            Self::Vertical => Bounds::new(cross, main, size.width, size.height),
        }
    }
}

/// An element's identity, stable across rebuilds while its position or key stays the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WidgetId(u64);

/// Whether a widget consumed an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The widget acted on the event; it goes no further.
    Handled,
    /// The event passes on to the default handling and then the application.
    Ignored,
}

/// A piece of interface: something that sizes itself, paints and may react to input.
///
/// Widgets are rebuilt on every view, so keep only the view's data in them. State that must
/// outlive a rebuild, such as a caret position, belongs in [`EventCx::state_mut`].
pub trait Widget<M> {
    /// The widget's children in paint order.
    fn children(&self) -> &[Element<M>] {
        &[]
    }

    /// The widget's children in paint order, mutably.
    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut []
    }

    /// The size the widget wants within `available`, where either extent may be infinite.
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size;

    /// Places the children within `bounds`, the widget's final position. Leaf widgets need not
    /// implement it.
    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        let _ = (cx, bounds);
    }

    /// Draws the widget at [`PaintCx::bounds`], then its children.
    fn paint(&self, cx: &mut PaintCx<'_>);

    /// Reacts to `event`. Pointer events arrive while the pointer is over an
    /// [interactive](Widget::interactive) widget or held by it, and keyboard events while the
    /// widget has focus.
    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let _ = (cx, event);
        Status::Ignored
    }

    /// The widget's share of leftover space along `axis` when its parent stacks along that axis,
    /// and whether it stretches across a parent stacking along the other axis. Zero means it
    /// keeps its measured size.
    fn flex(&self, axis: Axis) -> f32 {
        let _ = axis;
        0.0
    }

    /// Whether [`Widget::flex`] applies only along the parent stack's own axis, as a spacer's
    /// does, rather than making the parent flexible along both.
    fn main_axis_only(&self) -> bool {
        false
    }

    /// Whether the widget receives pointer events and hover.
    fn interactive(&self) -> bool {
        false
    }

    /// Whether the widget takes keyboard focus by click and by Tab.
    fn focusable(&self) -> bool {
        false
    }

    /// Whether Tab navigation visits this widget. Defaults to [`Widget::focusable`]; selectable
    /// static text overrides this to `false` so it takes click focus without becoming a Tab stop.
    fn tab_stop(&self) -> bool {
        self.focusable()
    }

    /// Whether pressing this widget, when it is not [focusable](Widget::focusable), leaves
    /// keyboard focus where it is instead of clearing it. Title bars and window buttons do, so
    /// moving the window keeps the caret in the text field.
    fn retains_focus(&self) -> bool {
        false
    }

    /// Whether the widget edits text, so the window should enable the input method while it has
    /// focus.
    fn accepts_text(&self) -> bool {
        false
    }

    /// Whether the widget edits multi-line text, for input method content hints.
    fn accepts_multiline_text(&self) -> bool {
        false
    }

    /// Whether this widget clips its children to its own bounds.
    fn clips_children(&self) -> bool {
        false
    }

    /// Whether this widget is actively coasting a kinetic scroll fling, so a touch down stops
    /// the fling instead of activating a child.
    fn is_flinging(&self, state: Option<&dyn Any>) -> bool {
        let _ = state;
        false
    }

    /// Whether an overlay owned by this widget (such as a scrollbar) should intercept pointer
    /// hit-testing at `(x, y)` before its children.
    fn captures_pointer_at(&self, bounds: Bounds, x: f32, y: f32, state: Option<&dyn Any>) -> bool {
        let _ = (bounds, x, y, state);
        false
    }

    /// Next scheduled repaint instant for low-frequency timers such as text cursor blinking.
    fn next_wake(
        &self,
        state: Option<&dyn Any>,
        now: Instant,
        blink: CursorBlink,
    ) -> Option<Instant> {
        let _ = (state, now, blink);
        None
    }

    /// The pointer image over the widget.
    fn cursor(&self) -> Cursor {
        Cursor::Default
    }

    /// A name for the widget's type, part of its identity.
    fn kind(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

/// A widget placed in the tree.
pub struct Element<M> {
    widget: Box<dyn Widget<M>>,
    name: Option<String>,
    key: Option<u64>,
    id: WidgetId,
    bounds: Bounds,
    measured: [Option<(Size, Size)>; 2],
}

impl<M> Element<M> {
    /// Wraps a widget.
    pub fn new(widget: impl Widget<M> + 'static) -> Self {
        Self {
            widget: Box::new(widget),
            name: None,
            key: None,
            id: WidgetId::default(),
            bounds: Bounds::default(),
            measured: [None, None],
        }
    }

    /// Gives the element an automation name, which tests and assistive technology use to find
    /// it. Names should be unique within a window.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Identifies the element by `key` instead of its position among its siblings, so its state
    /// follows it when items are inserted or reordered. Keys should be unique among siblings.
    #[must_use]
    pub fn key(mut self, key: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        self.key = Some(hasher.finish());
        self
    }

    /// The element's identity, assigned when the tree is mounted.
    pub const fn id(&self) -> WidgetId {
        self.id
    }

    /// Where the last layout placed the element.
    pub const fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// The widget.
    pub fn widget(&self) -> &dyn Widget<M> {
        self.widget.as_ref()
    }

    pub(crate) const fn has_name(&self) -> bool {
        self.name.is_some()
    }

    /// The widget's size within `available`, cached until the next layout.
    pub fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        for (proposal, size) in self.measured.iter().flatten() {
            if *proposal == available {
                return *size;
            }
        }
        let saved = cx.id;
        cx.id = self.id;
        let size = self.widget.measure(cx, available);
        cx.id = saved;
        self.measured[1] = self.measured[0];
        self.measured[0] = Some((available, size));
        size
    }

    /// Places the element at `bounds`.
    pub fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.bounds = bounds;
        let saved = cx.id;
        cx.id = self.id;
        self.widget.arrange(cx, bounds);
        cx.id = saved;
    }

    /// Paints the element and its children.
    pub fn paint(&self, cx: &mut PaintCx<'_>) {
        let saved = (cx.id, cx.bounds);
        (cx.id, cx.bounds) = (self.id, self.bounds);
        self.widget.paint(cx);
        (cx.id, cx.bounds) = saved;
    }

    /// The widget's flex along `axis`.
    pub fn flex(&self, axis: Axis) -> f32 {
        self.widget.flex(axis)
    }
}

/// Converts any widget into an [`Element`] with a name or key.
pub trait WidgetExt<M>: Widget<M> + Sized + 'static {
    /// The widget as an element with an automation name; see [`Element::name`].
    fn name(self, name: impl Into<String>) -> Element<M> {
        Element::new(self).name(name)
    }

    /// The widget as an element identified by `key`; see [`Element::key`].
    fn key(self, key: impl Hash) -> Element<M> {
        Element::new(self).key(key)
    }
}

impl<M, W: Widget<M> + Sized + 'static> WidgetExt<M> for W {}

type States = HashMap<WidgetId, Box<dyn Any>>;

/// What layout code may use.
pub struct LayoutCx<'a> {
    text: &'a mut TextSystem,
    theme: &'a Theme,
    window: &'a WindowState,
    states: &'a States,
    id: WidgetId,
    scale: f32,
}

impl<'a> LayoutCx<'a> {
    /// Fonts, for measuring text.
    pub fn text(&mut self) -> &mut TextSystem {
        self.text
    }

    /// The window's theme.
    pub const fn theme(&self) -> &'a Theme {
        self.theme
    }

    /// Physical pixels per logical pixel.
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// The window's state.
    pub const fn window(&self) -> &'a WindowState {
        self.window
    }

    /// The element's identity.
    pub const fn id(&self) -> WidgetId {
        self.id
    }

    /// The element's retained state, if it has stored any.
    pub fn state<T: 'static>(&self) -> Option<&'a T> {
        self.states
            .get(&self.id)
            .and_then(|state| state.as_ref().downcast_ref())
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Interaction {
    hover: Option<WidgetId>,
    pressed: Option<WidgetId>,
    press_inside: bool,
    focus: Option<WidgetId>,
    focus_visible: bool,
    window_focused: bool,
}

/// What painting code may use, for the element being painted.
pub struct PaintCx<'a> {
    scene: &'a mut Scene,
    text: &'a mut TextSystem,
    glyphs: &'a mut Glyphs,
    theme: &'a Theme,
    window: &'a WindowState,
    interaction: Interaction,
    states: &'a States,
    id: WidgetId,
    bounds: Bounds,
    now: Instant,
    cursor_blink: CursorBlink,
}

impl<'a> PaintCx<'a> {
    /// The display list.
    pub fn scene(&mut self) -> &mut Scene {
        self.scene
    }

    /// Fonts, for shaping text.
    pub fn text(&mut self) -> &mut TextSystem {
        self.text
    }

    /// The display list and fonts together, for drawing text.
    pub fn scene_and_text(&mut self) -> (&mut Scene, &mut TextSystem) {
        (self.scene, self.text)
    }

    /// The display list and the glyph cache together, for drawing
    /// [`controls::glyph`](thornyui::controls::glyph)s.
    pub fn scene_and_glyphs(&mut self) -> (&mut Scene, &mut Glyphs) {
        (self.scene, self.glyphs)
    }

    /// The window's theme.
    pub const fn theme(&self) -> &'a Theme {
        self.theme
    }

    /// The window's state.
    pub const fn window(&self) -> &'a WindowState {
        self.window
    }

    /// Where the element sits.
    pub const fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// The element's identity.
    pub const fn id(&self) -> WidgetId {
        self.id
    }

    /// Whether the pointer is over the element and no other element holds it.
    pub fn is_hovered(&self) -> bool {
        let Interaction { hover, pressed, .. } = self.interaction;
        hover == Some(self.id) && pressed.is_none_or(|pressed| pressed == self.id)
    }

    /// Whether the element holds a press and the pointer or finger is still over it.
    pub fn is_pressed(&self) -> bool {
        self.interaction.pressed == Some(self.id) && self.interaction.press_inside
    }

    /// Whether the element has keyboard focus in a focused window.
    pub fn has_focus(&self) -> bool {
        self.interaction.focus == Some(self.id) && self.interaction.window_focused
    }

    /// Whether the element has focus that arrived by keyboard, so it should draw a focus ring.
    pub fn focus_visible(&self) -> bool {
        self.has_focus() && self.interaction.focus_visible
    }

    /// Hover, press and visible focus in the form [`thornyui::controls`] draws.
    pub fn control_state(&self) -> ControlState {
        ControlState {
            hovered: self.is_hovered(),
            selected: self.is_pressed(),
            focused: self.focus_visible(),
        }
    }

    /// The element's retained state, if it has stored any.
    pub fn state<T: 'static>(&self) -> Option<&'a T> {
        self.states
            .get(&self.id)
            .and_then(|state| state.as_ref().downcast_ref())
    }

    /// The frame timestamp used for timed paint state such as cursor blinking.
    pub const fn now(&self) -> Instant {
        self.now
    }

    /// The active text cursor blink cadence.
    pub const fn cursor_blink(&self) -> CursorBlink {
        self.cursor_blink
    }
}

/// What event handling code may use, for the element receiving the event.
pub struct EventCx<'a, M> {
    messages: &'a mut Vec<M>,
    requests: &'a mut Vec<WindowRequest>,
    clipboard: &'a mut Vec<ClipboardRequest>,
    local_clipboard: &'a mut Option<String>,
    ime_cursors: &'a mut HashMap<WidgetId, Bounds>,
    arrange: &'a mut HashSet<WidgetId>,
    animating: &'a mut HashSet<WidgetId>,
    wakes: &'a mut HashMap<WidgetId, Instant>,
    text: &'a mut TextSystem,
    theme: &'a Theme,
    window: &'a WindowState,
    states: &'a mut States,
    repaint: &'a mut bool,
    id: WidgetId,
    bounds: Bounds,
    modifiers: Modifiers,
    has_focus: bool,
    pointer_kind: PointerKind,
    stylus: Option<Stylus>,
    drag_captured: &'a mut bool,
    now: Instant,
    scale: f32,
    reduce_motion: bool,
}

impl<'a, M> EventCx<'a, M> {
    /// Sends `message` to the application, which the host collects with [`Ui::take_messages`].
    pub fn emit(&mut self, message: M) {
        self.messages.push(message);
        *self.repaint = true;
    }

    /// Asks for the window to be painted again, after a change only the widget's state shows.
    pub fn request_paint(&mut self) {
        *self.repaint = true;
    }

    /// Asks for this widget to be arranged again at its existing bounds without re-measuring
    /// cached descendants, and repainted.
    pub fn request_arrange(&mut self) {
        self.arrange.insert(self.id);
        *self.repaint = true;
    }

    /// Asks to receive an [`Event::AnimationFrame`] on the next display frame.
    pub fn request_animation_frame(&mut self) {
        self.animating.insert(self.id);
    }

    /// Asks to receive an [`Event::AnimationFrame`] on the first display frame at or after
    /// `at`, for an animation that shows nothing new until then, such as a pause before a fade.
    /// The window draws nothing and sleeps until then. Any animation frame the widget receives
    /// earlier cancels the request, so the widget asks again for what it still needs.
    pub fn request_animation_frame_at(&mut self, at: Instant) {
        self.wakes
            .entry(self.id)
            .and_modify(|wake| *wake = (*wake).min(at))
            .or_insert(at);
    }

    /// Asks the window system to act on the window, for example to start moving it while the
    /// pointer button that pressed this widget is held.
    pub fn window_request(&mut self, request: WindowRequest) {
        self.requests.push(request);
    }

    /// Places `text` on the clipboard.
    pub fn copy(&mut self, text: String) {
        *self.local_clipboard = Some(text.clone());
        self.clipboard.push(ClipboardRequest::Copy(text));
    }

    /// Asks the host to read clipboard text and deliver it via [`Event::Paste`].
    pub fn request_paste(&mut self) {
        self.clipboard.push(ClipboardRequest::Paste(self.id));
    }

    /// Sets the caret rectangle relative to this widget's top-left corner, for input method
    /// candidate window placement.
    pub fn set_ime_cursor(&mut self, local_bounds: Bounds) {
        self.ime_cursors.insert(self.id, local_bounds);
    }

    /// Clears any custom input method caret rectangle for this widget.
    pub fn clear_ime_cursor(&mut self) {
        self.ime_cursors.remove(&self.id);
    }

    /// The window's state.
    pub const fn window(&self) -> &'a WindowState {
        self.window
    }

    /// Where the element sits.
    pub const fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// The element's identity.
    pub const fn id(&self) -> WidgetId {
        self.id
    }

    /// Modifiers held now.
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// Whether the element has keyboard focus.
    pub const fn has_focus(&self) -> bool {
        self.has_focus
    }

    /// Whether the current pointer event came from a mouse, a touchscreen or a stylus.
    pub const fn pointer_kind(&self) -> PointerKind {
        self.pointer_kind
    }

    /// The tool, pressure and tilt of the stylus when the current pointer event came from one.
    pub const fn stylus(&self) -> Option<Stylus> {
        self.stylus
    }

    /// Keeps the touch or stylus press this widget is handling from becoming a drag-scroll of an
    /// enclosing scroll container. The widget then receives the drag as [`Event::PointerMoved`],
    /// as it would from a mouse. Call it while handling [`Event::PointerPressed`], for example
    /// when the press lands on a scrollbar thumb or a slider.
    pub fn capture_drag(&mut self) {
        *self.drag_captured = true;
    }

    /// The timestamp of this event.
    pub const fn now(&self) -> Instant {
        self.now
    }

    /// Physical pixels per logical pixel.
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// Whether animations should settle immediately.
    pub const fn reduce_motion(&self) -> bool {
        self.reduce_motion
    }

    /// Fonts, for measuring text.
    pub fn text(&mut self) -> &mut TextSystem {
        self.text
    }

    /// The window's theme.
    pub const fn theme(&self) -> &'a Theme {
        self.theme
    }

    /// The element's retained state, created with its default on first use.
    ///
    /// State of a different type replaces what was stored.
    #[expect(
        clippy::missing_panics_doc,
        reason = "the downcast follows a check that the state is a T"
    )]
    pub fn state_mut<T: Default + 'static>(&mut self) -> &mut T {
        let state = self
            .states
            .entry(self.id)
            .or_insert_with(|| Box::new(T::default()));
        if !state.as_ref().is::<T>() {
            *state = Box::new(T::default());
        }
        state
            .as_mut()
            .downcast_mut()
            .expect("the state was just replaced with a T")
    }
}

/// Input that no widget handled, for the application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unhandled {
    /// A key press with no focused widget or one the focused widget ignored.
    Key(KeyEvent),
    /// Text an input method committed with nothing focused to take it.
    Text(String),
}

/// The last press, for counting multiple clicks.
#[derive(Clone, Copy, Debug)]
struct Click {
    at: Instant,
    x: f32,
    y: f32,
    button: PointerButton,
    target: WidgetId,
    count: u32,
}

/// A latched scroll target that keeps owning a gesture until it ends or times out.
#[derive(Clone, Copy, Debug)]
struct ScrollLatch {
    target: WidgetId,
    source: ScrollSource,
    last_at: Instant,
    pointer: (f32, f32),
}

/// What a drag gesture comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GestureSource {
    /// The touch point with this identifier.
    Touch(i32),
    /// The stylus tip.
    Stylus,
}

impl GestureSource {
    const fn kind(self) -> PointerKind {
        match self {
            Self::Touch(_) => PointerKind::Touch,
            Self::Stylus => PointerKind::Stylus,
        }
    }
}

/// A finger or stylus tip that is down: a press until it moves past the slop, then possibly a
/// drag-scroll that `scroller` took.
#[derive(Clone, Debug)]
struct Gesture {
    source: GestureSource,
    start: (f32, f32),
    last: (f32, f32),
    path: Vec<WidgetId>,
    scroller: Option<WidgetId>,
    /// Whether the pressed widget keeps the drag for itself with [`EventCx::capture_drag`].
    captured: bool,
}

/// A stylus in range of the window.
#[derive(Clone, Copy, Debug)]
struct StylusPointer {
    position: (f32, f32),
    info: Stylus,
}

/// One window's retained widget tree, interaction state and pending messages.
pub struct Ui<M> {
    root: Option<Element<M>>,
    theme: Theme,
    window: WindowState,
    glyphs: Glyphs,
    size: Size,
    scale: f32,
    interaction: Interaction,
    pointer: Option<(f32, f32)>,
    press_button: Option<PointerButton>,
    /// The device that made the press in progress, whose release alone ends it.
    press_kind: PointerKind,
    last_click: Option<Click>,
    scroll_latch: Option<ScrollLatch>,
    gesture: Option<Gesture>,
    stylus: Option<StylusPointer>,
    modifiers: Modifiers,
    states: States,
    ime_cursors: HashMap<WidgetId, Bounds>,
    messages: Vec<M>,
    requests: Vec<WindowRequest>,
    clipboard_requests: Vec<ClipboardRequest>,
    local_clipboard: Option<String>,
    needs_arrange: HashSet<WidgetId>,
    animating: HashSet<WidgetId>,
    /// When widgets asked for their next animation frame with
    /// [`EventCx::request_animation_frame_at`].
    wakes: HashMap<WidgetId, Instant>,
    needs_layout: bool,
    needs_paint: bool,
    reduce_motion: bool,
    cursor_blink: CursorBlink,
    last_now: Instant,
    scheduled_wake: Option<Instant>,
}

impl<M> Ui<M> {
    /// An empty interface drawn with `theme`.
    pub fn new(theme: Theme) -> Self {
        Self {
            root: None,
            theme,
            window: WindowState::default(),
            glyphs: Glyphs::new(),
            size: Size::ZERO,
            scale: 1.0,
            interaction: Interaction::default(),
            pointer: None,
            press_button: None,
            press_kind: PointerKind::Mouse,
            last_click: None,
            scroll_latch: None,
            gesture: None,
            stylus: None,
            modifiers: Modifiers::default(),
            states: States::new(),
            ime_cursors: HashMap::new(),
            messages: Vec::new(),
            requests: Vec::new(),
            clipboard_requests: Vec::new(),
            local_clipboard: None,
            needs_arrange: HashSet::new(),
            animating: HashSet::new(),
            wakes: HashMap::new(),
            needs_layout: true,
            needs_paint: true,
            reduce_motion: false,
            cursor_blink: CursorBlink::default(),
            last_now: Instant::now(),
            scheduled_wake: None,
        }
    }

    /// Configures whether scroll and bounce animations settle immediately.
    pub const fn set_reduce_motion(&mut self, reduce: bool) {
        self.reduce_motion = reduce;
    }

    /// Configures the text cursor blink cadence and idle timeout.
    pub fn set_cursor_blink(&mut self, blink: CursorBlink) {
        if self.cursor_blink != blink {
            self.cursor_blink = blink;
            self.scheduled_wake = self.next_blink_at(self.last_now);
            self.needs_paint = true;
        }
    }

    /// The configured text cursor blink cadence.
    pub const fn cursor_blink(&self) -> CursorBlink {
        self.cursor_blink
    }

    /// Whether any widget has requested an animation frame.
    pub fn is_animating(&self) -> bool {
        !self.animating.is_empty()
    }

    /// The next low-frequency deadline: the next text cursor blink flip, or the earliest
    /// animation frame a widget asked for with [`EventCx::request_animation_frame_at`].
    pub fn next_wake_at(&self, now: Instant) -> Option<Instant> {
        let widgets = self.wakes.values().copied().min();
        match (self.next_blink_at(now), widgets) {
            (Some(blink), Some(widgets)) => Some(blink.min(widgets)),
            (blink, widgets) => blink.or(widgets),
        }
    }

    /// When the focused widget's text cursor next blinks.
    fn next_blink_at(&self, now: Instant) -> Option<Instant> {
        if !self.interaction.window_focused {
            return None;
        }
        let id = self.interaction.focus?;
        let element = self.find(id)?;
        element.widget.next_wake(
            self.states.get(&id).map(Box::as_ref),
            now,
            self.cursor_blink,
        )
    }

    /// Advances low-frequency timers to `now`: a due cursor blink asks for a repaint, and
    /// widgets whose timed animation frame is due join the animating ones.
    ///
    /// Returns `true` when a repaint is needed.
    pub fn tick_wake_at(&mut self, now: Instant) -> bool {
        self.last_now = now;
        let animating = &mut self.animating;
        let before = animating.len();
        self.wakes.retain(|&id, &mut at| {
            let due = at <= now;
            if due {
                animating.insert(id);
            }
            !due
        });
        let woke = animating.len() != before;
        if self.scheduled_wake.is_some_and(|at| now >= at) {
            self.needs_paint = true;
            self.scheduled_wake = self.next_blink_at(now);
            true
        } else {
            if self.scheduled_wake.is_none() {
                self.scheduled_wake = self.next_blink_at(now);
            }
            woke
        }
    }

    /// The window's state as widgets see it.
    pub const fn window_state(&self) -> &WindowState {
        &self.window
    }

    /// Updates the window's state, such as its title or whether it is maximized.
    ///
    /// The window's focus also follows [`Input::WindowFocused`].
    pub fn set_window_state(&mut self, window: WindowState) {
        if window != self.window {
            self.interaction.window_focused = window.focused;
            self.window = window;
            self.needs_layout = true;
        }
    }

    /// The theme.
    pub const fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Replaces the theme.
    pub fn set_theme(&mut self, theme: Theme) {
        if theme != self.theme {
            self.theme = theme;
            self.needs_layout = true;
        }
    }

    /// The window's logical size.
    pub const fn size(&self) -> Size {
        self.size
    }

    /// Physical pixels per logical pixel.
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// Sets the window's logical size and scale.
    pub fn resize(&mut self, size: Size, scale: f32) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        if size != self.size || (scale - self.scale).abs() > f32::EPSILON {
            self.size = size;
            self.scale = scale;
            self.needs_layout = true;
        }
    }

    /// Replaces the tree with a freshly built one, keeping the state of elements whose identity
    /// is unchanged.
    pub fn set_root(&mut self, mut root: Element<M>) {
        let mut seen = HashSet::new();
        let mut focusable = HashSet::new();
        mount(&mut root, 0, 0, &mut seen, &mut focusable);
        self.states.retain(|id, _| seen.contains(id));
        self.ime_cursors.retain(|id, _| seen.contains(id));
        self.needs_arrange.retain(|id| seen.contains(id));
        self.animating.retain(|id| seen.contains(id));
        self.wakes.retain(|id, _| seen.contains(id));
        if self
            .scroll_latch
            .is_some_and(|latch| !seen.contains(&latch.target))
        {
            self.scroll_latch = None;
        }
        let interaction = &mut self.interaction;
        interaction.hover = interaction.hover.filter(|id| seen.contains(id));
        interaction.pressed = interaction.pressed.filter(|id| seen.contains(id));
        interaction.focus = interaction.focus.filter(|id| focusable.contains(id));
        if interaction.pressed.is_none() {
            interaction.press_inside = false;
            self.press_button = None;
        }
        self.root = Some(root);
        self.needs_layout = true;
    }

    /// Whether the window should be painted again.
    pub fn needs_paint(&self) -> bool {
        self.needs_paint || self.needs_layout || !self.needs_arrange.is_empty()
    }

    /// Lays the tree out to the window's size if anything changed since the last layout.
    pub fn layout(&mut self, text: &mut TextSystem) {
        if self.needs_layout {
            self.needs_layout = false;
            self.needs_arrange.clear();
            self.needs_paint = true;
            let Some(root) = self.root.as_mut() else {
                return;
            };
            forget_measurements(root);
            let mut cx = LayoutCx {
                text,
                theme: &self.theme,
                window: &self.window,
                states: &self.states,
                id: root.id,
                scale: self.scale,
            };
            root.measure(&mut cx, self.size);
            root.arrange(
                &mut cx,
                Bounds::new(0.0, 0.0, self.size.width, self.size.height),
            );
            self.refresh_hover(text);
            return;
        }
        if !self.needs_arrange.is_empty() {
            let ids: Vec<WidgetId> = self.needs_arrange.drain().collect();
            self.needs_paint = true;
            if let Some(root) = self.root.as_mut() {
                let mut cx = LayoutCx {
                    text,
                    theme: &self.theme,
                    window: &self.window,
                    states: &self.states,
                    id: root.id,
                    scale: self.scale,
                };
                for id in ids {
                    if let Some(element) = find_mut(root, id) {
                        let bounds = element.bounds;
                        element.arrange(&mut cx, bounds);
                    }
                }
            }
            self.refresh_hover(text);
        }
    }

    fn refresh_hover(&mut self, text: &mut TextSystem) {
        if self
            .gesture
            .as_ref()
            .is_some_and(|g| g.source.kind() == PointerKind::Touch)
        {
            return;
        }
        let (point, kind) = match self.stylus {
            Some(stylus) => (Some(stylus.position), PointerKind::Stylus),
            None => (self.pointer, PointerKind::Mouse),
        };
        if let (Some(root), Some((x, y))) = (&self.root, point) {
            let target = hit(root, x, y, &self.states);
            self.set_hover(target, kind, self.last_now, text);
            if let Some(pressed) = self.interaction.pressed {
                self.interaction.press_inside = self.interaction.hover == Some(pressed);
            }
        }
    }

    /// Makes `target` the hovered widget. The widget that stops being hovered receives
    /// [`Event::PointerLeft`] from the `kind` of device that hovered it.
    fn set_hover(
        &mut self,
        target: Option<WidgetId>,
        kind: PointerKind,
        now: Instant,
        text: &mut TextSystem,
    ) {
        let previous = self.interaction.hover;
        if target == previous {
            return;
        }
        self.interaction.hover = target;
        self.needs_paint = true;
        if let Some(previous) = previous {
            self.dispatch_at(previous, &Event::PointerLeft, now, kind, text);
        }
    }

    /// Advances active widget animations to `now` and runs any resulting re-arrangement.
    ///
    /// Returns whether any widget requested a paint or arrangement.
    pub fn animate_at(&mut self, now: Instant, text: &mut TextSystem) -> bool {
        self.last_now = now;
        if self.animating.is_empty() {
            return false;
        }
        self.layout(text);
        let ids: Vec<WidgetId> = self.animating.drain().collect();
        for id in ids {
            self.wakes.remove(&id);
            self.dispatch_at(
                id,
                &Event::AnimationFrame { now },
                now,
                PointerKind::Mouse,
                text,
            );
        }
        self.layout(text);
        self.needs_paint
    }

    /// Paints the tree into `scene`, laying it out first if needed.
    pub fn paint(&mut self, scene: &mut Scene, text: &mut TextSystem) {
        self.layout(text);
        self.needs_paint = false;
        self.scheduled_wake = self.next_blink_at(self.last_now);
        let Some(root) = self.root.as_ref() else {
            return;
        };
        let mut cx = PaintCx {
            scene,
            text,
            glyphs: &mut self.glyphs,
            theme: &self.theme,
            window: &self.window,
            interaction: self.interaction,
            states: &self.states,
            id: root.id,
            bounds: root.bounds,
            now: self.last_now,
            cursor_blink: self.cursor_blink,
        };
        root.paint(&mut cx);
    }

    /// Routes `input` to widgets and returns what none of them handled.
    ///
    /// Messages the widgets emit wait in [`Ui::take_messages`], and their requests of the window
    /// in [`Ui::take_window_requests`].
    pub fn input(&mut self, input: Input, text: &mut TextSystem) -> Option<Unhandled> {
        self.input_at(input, Instant::now(), text)
    }

    /// [`Ui::input`] for input that happened at `now`, which decides whether presses count as
    /// double clicks and drives scroll physics timestamps.
    pub fn input_at(
        &mut self,
        input: Input,
        now: Instant,
        text: &mut TextSystem,
    ) -> Option<Unhandled> {
        self.last_now = now;
        self.layout(text);
        let unhandled = self.route_input(input, now, text);
        self.scheduled_wake = self.next_blink_at(now);
        unhandled
    }

    fn route_input(
        &mut self,
        input: Input,
        now: Instant,
        text: &mut TextSystem,
    ) -> Option<Unhandled> {
        match input {
            Input::PointerMoved { x, y } => self.pointer_moved(x, y, now, text),
            Input::PointerLeft => {
                self.pointer = None;
                self.scroll_latch = None;
                let target = self.stylus.and_then(|stylus| self.hit_at(stylus.position));
                self.set_hover(target, PointerKind::Mouse, now, text);
                if self.press_kind == PointerKind::Mouse {
                    self.cancel_press(now, text);
                }
            }
            Input::PointerButton {
                button,
                pressed: true,
            } => self.press(button, now, text),
            Input::PointerButton {
                button,
                pressed: false,
            } => self.release(button, now, text),
            Input::Scroll {
                delta_x,
                delta_y,
                unit,
                source,
                stop_x,
                stop_y,
                time_ms,
            } => self.scroll(
                delta_x, delta_y, unit, source, stop_x, stop_y, time_ms, now, text,
            ),
            Input::TouchDown { .. }
            | Input::TouchMotion { .. }
            | Input::TouchUp { .. }
            | Input::TouchCancel
            | Input::StylusMoved { .. }
            | Input::StylusDown { .. }
            | Input::StylusUp { .. }
            | Input::StylusButton { .. }
            | Input::StylusLeft => self.route_touch_or_stylus(&input, now, text),
            Input::Key(event) => return self.key(event, now, text),
            Input::Commit(committed) => {
                let handled = self.interaction.focus.is_some_and(|focus| {
                    self.dispatch_at(
                        focus,
                        &Event::Text(committed.clone()),
                        now,
                        PointerKind::Mouse,
                        text,
                    ) == Status::Handled
                });
                if !handled {
                    return Some(Unhandled::Text(committed));
                }
            }
            Input::Preedit(preedit) => {
                if let Some(focus) = self.interaction.focus {
                    self.dispatch_at(
                        focus,
                        &Event::Preedit(preedit),
                        now,
                        PointerKind::Mouse,
                        text,
                    );
                }
            }
            Input::Paste {
                target,
                text: pasted,
            } => {
                let focus = self.interaction.focus;
                if let Some(id) = focus
                    && target.is_none_or(|wanted| wanted == id)
                {
                    self.dispatch_at(id, &Event::Paste(pasted), now, PointerKind::Mouse, text);
                }
            }
            Input::WindowFocused(focused) => {
                self.interaction.window_focused = focused;
                self.window.focused = focused;
                self.needs_paint = true;
                if focused {
                    if let Some(focus) = self.interaction.focus {
                        self.dispatch_at(focus, &Event::FocusGained, now, PointerKind::Mouse, text);
                    }
                } else {
                    self.modifiers = Modifiers::default();
                    self.scroll_latch = None;
                    self.cancel_gesture(now, text);
                    self.cancel_press(now, text);
                }
            }
            Input::Modifiers(modifiers) => self.modifiers = modifiers,
        }
        None
    }

    fn route_touch_or_stylus(&mut self, input: &Input, now: Instant, text: &mut TextSystem) {
        match *input {
            Input::TouchDown { id, x, y, time_ms } => {
                // A hand resting on the screen while a stylus is in range is not input.
                if self.stylus.is_none() {
                    self.begin_gesture(GestureSource::Touch(id), x, y, time_ms, now, text);
                }
            }
            Input::TouchMotion { id, x, y, time_ms } => {
                if self.gesture_from(GestureSource::Touch(id)) {
                    self.gesture_motion(x, y, time_ms, now, text);
                }
            }
            Input::TouchUp { id, time_ms } => {
                if self.gesture_from(GestureSource::Touch(id)) {
                    self.end_gesture(time_ms, now, text);
                }
            }
            Input::TouchCancel => {
                if self
                    .gesture
                    .as_ref()
                    .is_some_and(|g| g.source.kind() == PointerKind::Touch)
                {
                    self.cancel_gesture(now, text);
                }
            }
            Input::StylusMoved {
                x,
                y,
                stylus,
                time_ms,
            } => self.stylus_moved(x, y, stylus, time_ms, now, text),
            Input::StylusDown { time_ms } => {
                if let Some(stylus) = self.stylus
                    && self.gesture.is_none()
                {
                    let (x, y) = stylus.position;
                    self.begin_gesture(GestureSource::Stylus, x, y, time_ms, now, text);
                }
            }
            Input::StylusUp { time_ms } => {
                if self.gesture_from(GestureSource::Stylus) {
                    self.end_gesture(time_ms, now, text);
                }
            }
            Input::StylusButton { button, pressed } => {
                if let Some(stylus) = self.stylus {
                    let (x, y) = stylus.position;
                    if pressed {
                        self.press_at(x, y, button, PointerKind::Stylus, now, text);
                    } else {
                        self.release_at(x, y, button, PointerKind::Stylus, now, text);
                    }
                }
            }
            Input::StylusLeft => self.stylus_left(now, text),
            _ => {}
        }
    }

    fn pointer_moved(&mut self, x: f32, y: f32, now: Instant, text: &mut TextSystem) {
        self.pointer = Some((x, y));
        if let Some(latch) = self.scroll_latch
            && (x - latch.pointer.0).hypot(y - latch.pointer.1) > SCROLL_LATCH_MOVE_LIMIT
        {
            self.scroll_latch = None;
        }
        self.hover_moved(x, y, PointerKind::Mouse, now, text);
    }

    /// Moves the hover to what a mouse or a hovering stylus points at, and sends the movement to
    /// the widget that the same device pressed, or else to the hovered widget.
    fn hover_moved(
        &mut self,
        x: f32,
        y: f32,
        kind: PointerKind,
        now: Instant,
        text: &mut TextSystem,
    ) {
        let target = self.hit(x, y);
        self.set_hover(target, kind, now, text);
        let pressed = self.interaction.pressed.filter(|_| self.press_kind == kind);
        if let Some(pressed) = pressed {
            self.interaction.press_inside = target == Some(pressed);
        }
        if let Some(target) = pressed.or(target) {
            self.dispatch_at(target, &Event::PointerMoved { x, y }, now, kind, text);
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "scroll event parameters from Input::Scroll"
    )]
    fn scroll(
        &mut self,
        delta_x: f32,
        delta_y: f32,
        unit: ScrollUnit,
        source: ScrollSource,
        stop_x: bool,
        stop_y: bool,
        time_ms: u32,
        now: Instant,
        text: &mut TextSystem,
    ) {
        let (x, y) = self.pointer.unwrap_or((0.0, 0.0));
        // Shift turns a mouse wheel or other one-dimensional scroller sideways. Trackpads already
        // scroll along both axes, so their deltas pass through unchanged.
        let (delta_x, delta_y, stop_x, stop_y) =
            if self.modifiers.shift && source != ScrollSource::Finger {
                (delta_y, delta_x, stop_y, stop_x)
            } else {
                (delta_x, delta_y, stop_x, stop_y)
            };
        let event = ScrollEvent {
            x,
            y,
            delta_x,
            delta_y,
            unit,
            source,
            stop_x,
            stop_y,
            time_ms,
        };
        let latched = self.scroll_latch.filter(|latch| {
            let valid_time = latch.source == ScrollSource::Finger
                || now.saturating_duration_since(latch.last_at) <= SCROLL_LATCH_TIMEOUT;
            let same_source = latch.source == source;
            let valid_pos =
                (x - latch.pointer.0).hypot(y - latch.pointer.1) <= SCROLL_LATCH_MOVE_LIMIT;
            valid_time && same_source && valid_pos && self.find(latch.target).is_some()
        });
        if let Some(mut latch) = latched {
            self.dispatch_at(
                latch.target,
                &Event::Scroll(event),
                now,
                PointerKind::Mouse,
                text,
            );
            let ended = source == ScrollSource::Finger && (stop_x || stop_y);
            if ended {
                self.scroll_latch = None;
            } else {
                latch.last_at = now;
                self.scroll_latch = Some(latch);
            }
            return;
        }
        self.scroll_latch = None;
        let path = self.hit_path(x, y);
        for id in path.into_iter().rev() {
            if self.dispatch_at(id, &Event::Scroll(event), now, PointerKind::Mouse, text)
                == Status::Handled
            {
                let ended = source == ScrollSource::Finger && (stop_x || stop_y);
                if !ended {
                    self.scroll_latch = Some(ScrollLatch {
                        target: id,
                        source,
                        last_at: now,
                        pointer: (x, y),
                    });
                }
                break;
            }
        }
    }

    fn stylus_moved(
        &mut self,
        x: f32,
        y: f32,
        stylus: Stylus,
        time_ms: u32,
        now: Instant,
        text: &mut TextSystem,
    ) {
        let entering = self.stylus.is_none();
        self.stylus = Some(StylusPointer {
            position: (x, y),
            info: stylus,
        });
        if entering
            && self
                .gesture
                .as_ref()
                .is_some_and(|g| g.source.kind() == PointerKind::Touch)
        {
            // Palm rejection: the hand holding the stylus rests on the screen.
            self.cancel_gesture(now, text);
        }
        if self.gesture_from(GestureSource::Stylus) {
            self.gesture_motion(x, y, time_ms, now, text);
        } else {
            self.hover_moved(x, y, PointerKind::Stylus, now, text);
        }
    }

    fn stylus_left(&mut self, now: Instant, text: &mut TextSystem) {
        if self.stylus.is_none() {
            return;
        }
        if self.gesture_from(GestureSource::Stylus) {
            self.cancel_gesture(now, text);
        }
        if self.press_kind == PointerKind::Stylus {
            self.cancel_press(now, text);
        }
        self.stylus = None;
        let target = self.pointer.and_then(|pointer| self.hit_at(pointer));
        self.set_hover(target, PointerKind::Stylus, now, text);
    }

    /// Whether the drag gesture in progress comes from `source`.
    fn gesture_from(&self, source: GestureSource) -> bool {
        self.gesture.as_ref().is_some_and(|g| g.source == source)
    }

    /// A finger or the stylus tip went down: a press that becomes a drag-scroll once it moves
    /// far enough over a scroll container.
    fn begin_gesture(
        &mut self,
        source: GestureSource,
        x: f32,
        y: f32,
        time_ms: u32,
        now: Instant,
        text: &mut TextSystem,
    ) {
        if self.gesture.is_some() {
            return;
        }
        let kind = source.kind();
        let path = self.hit_path(x, y);
        // If a scrollable ancestor on the path is actively flinging, catch the fling and swallow
        // the tap so it never accidentally activates a button.
        for &widget_id in path.iter().rev() {
            let flinging = self.find(widget_id).is_some_and(|el| {
                el.widget
                    .is_flinging(self.states.get(&widget_id).map(Box::as_ref))
            });
            if flinging {
                let start = Event::DragScrollStart {
                    x,
                    y,
                    dx: 0.0,
                    dy: 0.0,
                    time_ms,
                };
                self.dispatch_at(widget_id, &start, now, kind, text);
                self.gesture = Some(Gesture {
                    source,
                    start: (x, y),
                    last: (x, y),
                    path,
                    scroller: Some(widget_id),
                    captured: false,
                });
                return;
            }
        }
        self.gesture = Some(Gesture {
            source,
            start: (x, y),
            last: (x, y),
            path,
            scroller: None,
            captured: false,
        });
        self.press_at(x, y, PointerButton::Left, kind, now, text);
    }

    fn gesture_motion(
        &mut self,
        x: f32,
        y: f32,
        time_ms: u32,
        now: Instant,
        text: &mut TextSystem,
    ) {
        let Some(gesture) = self.gesture.as_mut() else {
            return;
        };
        let kind = gesture.source.kind();
        let (prev_x, prev_y) = gesture.last;
        let (start_x, start_y) = gesture.start;
        gesture.last = (x, y);
        if let Some(scroller) = gesture.scroller {
            let event = Event::DragScrollMove {
                x,
                y,
                dx: x - prev_x,
                dy: y - prev_y,
                time_ms,
            };
            self.dispatch_at(scroller, &event, now, kind, text);
            return;
        }
        let slop = if kind == PointerKind::Stylus {
            STYLUS_SLOP
        } else {
            TOUCH_SLOP
        };
        if !gesture.captured && (x - start_x).hypot(y - start_y) >= slop {
            let path = gesture.path.clone();
            let start_event = Event::DragScrollStart {
                x,
                y,
                dx: x - start_x,
                dy: y - start_y,
                time_ms,
            };
            for widget_id in path.into_iter().rev() {
                if self.dispatch_at(widget_id, &start_event, now, kind, text) == Status::Handled {
                    if let Some(gesture) = self.gesture.as_mut() {
                        gesture.scroller = Some(widget_id);
                    }
                    self.cancel_press(now, text);
                    return;
                }
            }
        }
        if kind == PointerKind::Stylus {
            let target = self.hit(x, y);
            self.set_hover(target, kind, now, text);
        }
        if let Some(pressed) = self.interaction.pressed.filter(|_| self.press_kind == kind) {
            let inside = self
                .find(pressed)
                .is_some_and(|el| el.bounds.contains(x, y));
            if inside != self.interaction.press_inside {
                self.interaction.press_inside = inside;
                self.needs_paint = true;
            }
            self.dispatch_at(pressed, &Event::PointerMoved { x, y }, now, kind, text);
        }
    }

    fn end_gesture(&mut self, time_ms: u32, now: Instant, text: &mut TextSystem) {
        let Some(gesture) = self.gesture.take() else {
            return;
        };
        let kind = gesture.source.kind();
        if let Some(scroller) = gesture.scroller {
            self.dispatch_at(scroller, &Event::DragScrollEnd { time_ms }, now, kind, text);
            return;
        }
        let (x, y) = gesture.last;
        self.release_at(x, y, PointerButton::Left, kind, now, text);
    }

    fn cancel_gesture(&mut self, now: Instant, text: &mut TextSystem) {
        let Some(gesture) = self.gesture.take() else {
            return;
        };
        let kind = gesture.source.kind();
        if let Some(scroller) = gesture.scroller {
            self.dispatch_at(scroller, &Event::DragScrollCancel, now, kind, text);
        } else if self.press_kind == kind {
            self.cancel_press(now, text);
        }
    }

    fn press(&mut self, button: PointerButton, now: Instant, text: &mut TextSystem) {
        let Some((x, y)) = self.pointer else {
            return;
        };
        self.press_at(x, y, button, PointerKind::Mouse, now, text);
    }

    fn press_at(
        &mut self,
        x: f32,
        y: f32,
        button: PointerButton,
        kind: PointerKind,
        now: Instant,
        text: &mut TextSystem,
    ) {
        if self.interaction.pressed.is_some() {
            return;
        }
        let target = self.hit(x, y);
        let retains = target.is_some_and(|id| {
            self.find(id).is_some_and(|element| {
                !element.widget.focusable() && element.widget.retains_focus()
            })
        });
        if !retains {
            let focus = target.filter(|id| self.is_focusable(*id));
            self.interaction.focus_visible = false;
            self.set_focus(focus, now, text);
        }
        let Some(target) = target else {
            self.last_click = None;
            return;
        };
        let max_dist = match kind {
            PointerKind::Mouse => MULTI_CLICK_DISTANCE,
            PointerKind::Touch => MULTI_CLICK_DISTANCE_TOUCH,
            PointerKind::Stylus => MULTI_CLICK_DISTANCE_STYLUS,
        };
        let clicks = match self.last_click {
            Some(last)
                if last.target == target
                    && last.button == button
                    && now.saturating_duration_since(last.at) <= MULTI_CLICK_INTERVAL
                    && (x - last.x).hypot(y - last.y) <= max_dist =>
            {
                last.count.saturating_add(1)
            }
            _ => 1,
        };
        self.last_click = Some(Click {
            at: now,
            x,
            y,
            button,
            target,
            count: clicks,
        });
        self.interaction.pressed = Some(target);
        self.interaction.press_inside = true;
        self.press_button = Some(button);
        self.press_kind = kind;
        self.needs_paint = true;
        let event = Event::PointerPressed {
            x,
            y,
            button,
            clicks,
        };
        self.dispatch_at(target, &event, now, kind, text);
    }

    fn release(&mut self, button: PointerButton, now: Instant, text: &mut TextSystem) {
        let (x, y) = self.pointer.unwrap_or((f32::NAN, f32::NAN));
        self.release_at(x, y, button, PointerKind::Mouse, now, text);
    }

    fn release_at(
        &mut self,
        x: f32,
        y: f32,
        button: PointerButton,
        kind: PointerKind,
        now: Instant,
        text: &mut TextSystem,
    ) {
        if self.press_button != Some(button) || self.press_kind != kind {
            return;
        }
        self.press_button = None;
        self.interaction.press_inside = false;
        if let Some(pressed) = self.interaction.pressed.take() {
            self.needs_paint = true;
            self.dispatch_at(
                pressed,
                &Event::PointerReleased { x, y, button },
                now,
                kind,
                text,
            );
        }
    }

    fn cancel_press(&mut self, now: Instant, text: &mut TextSystem) {
        self.press_button = None;
        self.interaction.press_inside = false;
        if let Some(pressed) = self.interaction.pressed.take() {
            self.needs_paint = true;
            self.dispatch_at(
                pressed,
                &Event::PointerCancelled,
                now,
                self.press_kind,
                text,
            );
        }
    }

    fn key(&mut self, event: KeyEvent, now: Instant, text: &mut TextSystem) -> Option<Unhandled> {
        self.modifiers = event.modifiers;
        let focus = self.interaction.focus;
        if !event.pressed {
            if let Some(focus) = focus {
                self.dispatch_at(focus, &Event::Key(event), now, PointerKind::Mouse, text);
            }
            return None;
        }
        if let Some(focus) = focus {
            if self.dispatch_at(
                focus,
                &Event::Key(event.clone()),
                now,
                PointerKind::Mouse,
                text,
            ) == Status::Handled
            {
                return None;
            }
            if let Some(typed) = event.typed_text()
                && self.dispatch_at(
                    focus,
                    &Event::Text(typed.to_owned()),
                    now,
                    PointerKind::Mouse,
                    text,
                ) == Status::Handled
            {
                return None;
            }
        }
        if event.key == Key::Tab && !event.modifiers.command() {
            self.move_focus_at(!event.modifiers.shift, now, text);
            return None;
        }
        Some(Unhandled::Key(event))
    }

    /// Moves keyboard focus to the next tab-stop element in tree order, or the previous one
    /// when `forward` is false, wrapping around.
    pub fn move_focus(&mut self, forward: bool, text: &mut TextSystem) {
        self.move_focus_at(forward, Instant::now(), text);
    }

    fn move_focus_at(&mut self, forward: bool, now: Instant, text: &mut TextSystem) {
        let mut order = Vec::new();
        if let Some(root) = &self.root {
            focus_order(root, &mut order);
        }
        if order.is_empty() {
            return;
        }
        let count = order.len();
        let current = self
            .interaction
            .focus
            .and_then(|focus| order.iter().position(|id| *id == focus));
        let next = match (current, forward) {
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        self.interaction.focus_visible = true;
        self.needs_paint = true;
        self.set_focus(Some(order[next]), now, text);
        self.reveal(order[next], now, text);
    }

    /// Scrolls each scroll container around `id`, innermost first, so the element shows. Laying
    /// out after each container lets the next one see where the element ended up.
    fn reveal(&mut self, id: WidgetId, now: Instant, text: &mut TextSystem) {
        let mut path = Vec::new();
        if let Some(root) = &self.root {
            path_to(root, id, &mut path);
        }
        path.pop();
        for container in path.into_iter().rev() {
            self.layout(text);
            let Some(target) = self.find(id).map(|element| element.bounds) else {
                return;
            };
            self.dispatch_at(
                container,
                &Event::Reveal(target),
                now,
                PointerKind::Mouse,
                text,
            );
        }
        self.layout(text);
    }

    fn set_focus(&mut self, focus: Option<WidgetId>, now: Instant, text: &mut TextSystem) {
        let previous = self.interaction.focus;
        if previous == focus {
            return;
        }
        self.interaction.focus = focus;
        self.needs_paint = true;
        if let Some(previous) = previous {
            self.dispatch_at(previous, &Event::FocusLost, now, PointerKind::Mouse, text);
        }
        if let Some(focus) = focus {
            self.dispatch_at(focus, &Event::FocusGained, now, PointerKind::Mouse, text);
        }
    }

    fn dispatch_at(
        &mut self,
        id: WidgetId,
        event: &Event,
        now: Instant,
        pointer_kind: PointerKind,
        text: &mut TextSystem,
    ) -> Status {
        let Some(element) = self.root.as_mut().and_then(|root| find_mut(root, id)) else {
            return Status::Ignored;
        };
        let requests = self.requests.len();
        let mut captured = false;
        let mut cx = EventCx {
            messages: &mut self.messages,
            requests: &mut self.requests,
            clipboard: &mut self.clipboard_requests,
            local_clipboard: &mut self.local_clipboard,
            ime_cursors: &mut self.ime_cursors,
            arrange: &mut self.needs_arrange,
            animating: &mut self.animating,
            wakes: &mut self.wakes,
            text,
            theme: &self.theme,
            window: &self.window,
            states: &mut self.states,
            repaint: &mut self.needs_paint,
            id,
            bounds: element.bounds,
            modifiers: self.modifiers,
            has_focus: self.interaction.focus == Some(id),
            pointer_kind,
            stylus: self
                .stylus
                .filter(|_| pointer_kind == PointerKind::Stylus)
                .map(|stylus| stylus.info),
            drag_captured: &mut captured,
            now,
            scale: self.scale,
            reduce_motion: self.reduce_motion,
        };
        let status = element.widget.event(&mut cx, event);
        if captured && let Some(gesture) = &mut self.gesture {
            gesture.captured = true;
        }
        // A move or resize carries the window along with the pointer, so the next press lands
        // where the last one did without being a double click.
        if self.requests[requests..]
            .iter()
            .any(|request| matches!(request, WindowRequest::Drag | WindowRequest::Resize(_)))
        {
            self.last_click = None;
        }
        status
    }

    fn hit(&self, x: f32, y: f32) -> Option<WidgetId> {
        self.root
            .as_ref()
            .and_then(|root| hit(root, x, y, &self.states))
    }

    fn hit_at(&self, (x, y): (f32, f32)) -> Option<WidgetId> {
        self.hit(x, y)
    }

    fn hit_path(&self, x: f32, y: f32) -> Vec<WidgetId> {
        let mut path = Vec::new();
        if let Some(root) = &self.root {
            collect_hit_path(root, x, y, &mut path);
        }
        path
    }

    fn is_focusable(&self, id: WidgetId) -> bool {
        self.find(id)
            .is_some_and(|element| element.widget.focusable())
    }

    fn find(&self, id: WidgetId) -> Option<&Element<M>> {
        self.root.as_ref().and_then(|root| find(root, id))
    }

    /// The messages widgets emitted since the last call, oldest first.
    pub fn take_messages(&mut self) -> Vec<M> {
        std::mem::take(&mut self.messages)
    }

    /// The window requests widgets asked for since the last call, oldest first.
    pub fn take_window_requests(&mut self) -> Vec<WindowRequest> {
        std::mem::take(&mut self.requests)
    }

    /// The clipboard requests widgets emitted since the last call, oldest first.
    pub fn take_clipboard_requests(&mut self) -> Vec<ClipboardRequest> {
        std::mem::take(&mut self.clipboard_requests)
    }

    /// The most recently copied text recorded locally in this [`Ui`].
    pub fn local_clipboard(&self) -> Option<&str> {
        self.local_clipboard.as_deref()
    }

    /// The pointer image for the element under or holding the pointer.
    pub fn cursor(&self) -> Cursor {
        self.interaction
            .pressed
            .or(self.interaction.hover)
            .and_then(|id| self.find(id))
            .map_or(Cursor::Default, |element| element.widget.cursor())
    }

    /// The focused element's bounds (or its reported caret rectangle) when it edits text in a
    /// focused window, clipped by ancestor scroll viewports, where an input method should place
    /// its candidate window.
    pub fn ime_area(&self) -> Option<Bounds> {
        if !self.interaction.window_focused {
            return None;
        }
        let id = self.interaction.focus?;
        let root = self.root.as_ref()?;
        let (element, clip) = find_with_clip(root, id, Bounds::EVERYTHING)?;
        if !element.widget.accepts_text() {
            return None;
        }
        let rect = if let Some(&local) = self.ime_cursors.get(&id) {
            Bounds::new(
                element.bounds.x + local.x,
                element.bounds.y + local.y,
                local.width,
                local.height,
            )
        } else {
            element.bounds
        };
        let visible = rect.intersect(clip);
        (!visible.is_empty()).then_some(visible)
    }

    /// Whether the currently focused widget edits multi-line text.
    pub fn ime_multiline(&self) -> bool {
        self.interaction
            .focus
            .and_then(|id| self.find(id))
            .is_some_and(|element| element.widget.accepts_multiline_text())
    }

    /// The focused element.
    pub const fn focus(&self) -> Option<WidgetId> {
        self.interaction.focus
    }

    /// The element under the pointer or the hovering stylus.
    pub const fn hover(&self) -> Option<WidgetId> {
        self.interaction.hover
    }

    /// The element a mouse button, finger or stylus is pressing.
    pub const fn pressed(&self) -> Option<WidgetId> {
        self.interaction.pressed
    }

    /// The retained state of the widget `id`, if it stored any of type `T`.
    #[cfg(test)]
    pub(crate) fn widget_state<T: 'static>(&self, id: WidgetId) -> Option<&T> {
        self.states.get(&id).and_then(|state| state.downcast_ref())
    }

    /// The identity and bounds of the element with automation name `name`.
    pub fn find_named(&self, name: &str) -> Option<(WidgetId, Bounds)> {
        let mut found = None;
        if let Some(root) = &self.root {
            visit(root, &mut |element| {
                if found.is_none() && element.name.as_deref() == Some(name) {
                    found = Some((element.id, element.bounds));
                }
            });
        }
        found
    }

    /// The visible bounds of the element with automation name `name`, intersected with ancestor
    /// clipping viewports.
    pub fn visible_bounds(&self, name: &str) -> Option<Bounds> {
        let root = self.root.as_ref()?;
        let (id, _) = self.find_named(name)?;
        let (element, clip) = find_with_clip(root, id, Bounds::EVERYTHING)?;
        Some(element.bounds.intersect(clip))
    }

    /// Every named element and its bounds, in tree order.
    pub fn named(&self) -> Vec<(String, Bounds)> {
        let mut named = Vec::new();
        if let Some(root) = &self.root {
            visit(root, &mut |element| {
                if let Some(name) = &element.name {
                    named.push((name.clone(), element.bounds));
                }
            });
        }
        named
    }
}

fn mount<M>(
    element: &mut Element<M>,
    parent: u64,
    index: usize,
    seen: &mut HashSet<WidgetId>,
    focusable: &mut HashSet<WidgetId>,
) {
    let mut hasher = DefaultHasher::new();
    parent.hash(&mut hasher);
    match element.key {
        Some(key) => (1_u8, key).hash(&mut hasher),
        None => (0_u8, index).hash(&mut hasher),
    }
    element.widget.kind().hash(&mut hasher);
    let id = hasher.finish();
    element.id = WidgetId(id);
    seen.insert(element.id);
    if element.widget.focusable() {
        focusable.insert(element.id);
    }
    for (index, child) in element.widget.children_mut().iter_mut().enumerate() {
        mount(child, id, index, seen, focusable);
    }
}

fn forget_measurements<M>(element: &mut Element<M>) {
    element.measured = [None, None];
    for child in element.widget.children_mut() {
        forget_measurements(child);
    }
}

fn hit<M>(element: &Element<M>, x: f32, y: f32, states: &States) -> Option<WidgetId> {
    if !element.bounds.contains(x, y) {
        return None;
    }
    if element.widget.captures_pointer_at(
        element.bounds,
        x,
        y,
        states.get(&element.id).map(Box::as_ref),
    ) {
        return Some(element.id);
    }
    element
        .widget
        .children()
        .iter()
        .rev()
        .find_map(|child| hit(child, x, y, states))
        .or_else(|| element.widget.interactive().then_some(element.id))
}

fn collect_hit_path<M>(element: &Element<M>, x: f32, y: f32, path: &mut Vec<WidgetId>) -> bool {
    if !element.bounds.contains(x, y) {
        return false;
    }
    path.push(element.id);
    for child in element.widget.children().iter().rev() {
        if collect_hit_path(child, x, y, path) {
            break;
        }
    }
    true
}

fn find<M>(element: &Element<M>, id: WidgetId) -> Option<&Element<M>> {
    if element.id == id {
        return Some(element);
    }
    element
        .widget
        .children()
        .iter()
        .find_map(|child| find(child, id))
}

fn find_with_clip<M>(
    element: &Element<M>,
    id: WidgetId,
    clip: Bounds,
) -> Option<(&Element<M>, Bounds)> {
    if element.id == id {
        return Some((element, clip));
    }
    let child_clip = if element.widget.clips_children() {
        clip.intersect(element.bounds)
    } else {
        clip
    };
    element
        .widget
        .children()
        .iter()
        .find_map(|child| find_with_clip(child, id, child_clip))
}

fn find_mut<M>(element: &mut Element<M>, id: WidgetId) -> Option<&mut Element<M>> {
    if element.id == id {
        return Some(element);
    }
    element
        .widget
        .children_mut()
        .iter_mut()
        .find_map(|child| find_mut(child, id))
}

/// Pushes the ids from `element` down to `id` onto `path`, both included. Returns whether `id`
/// is in the subtree; `path` is left as it was if not.
fn path_to<M>(element: &Element<M>, id: WidgetId, path: &mut Vec<WidgetId>) -> bool {
    path.push(element.id);
    if element.id == id
        || element
            .widget
            .children()
            .iter()
            .any(|child| path_to(child, id, path))
    {
        return true;
    }
    path.pop();
    false
}

fn focus_order<M>(element: &Element<M>, order: &mut Vec<WidgetId>) {
    visit(element, &mut |element| {
        if element.widget.tab_stop() {
            order.push(element.id);
        }
    });
}

fn visit<M>(element: &Element<M>, f: &mut impl FnMut(&Element<M>)) {
    f(element);
    for child in element.widget.children() {
        visit(child, f);
    }
}
