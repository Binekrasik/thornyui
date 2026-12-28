//! The retained widget tree: identity, layout, painting and input routing.
//!
//! An application's `view` builds a fresh tree of [`Element`]s whenever its state changes.
//! [`Ui`] gives each element an identity from its position in the tree, or from an explicit
//! [`Element::key`], so hover, press, focus and per-widget state such as a text caret survive the
//! rebuild. State whose element disappears is dropped.
//!
//! # Event routing
//!
//! Pointer, touch, key and text events have a target: the interactive widget under the pointer
//! or finger, the widget holding the press, or the focused widget. They travel in three phases:
//! down from the root through [`Widget::capture`] of each ancestor, to the target's
//! [`Widget::event`], and back up through [`Widget::bubble`] of each ancestor, innermost first.
//! The first handler that returns [`Status::Handled`] stops the event. A key or text event that
//! nobody handles goes to the host as [`Unhandled`].
mod context;
mod element;
pub(crate) mod state;
pub(crate) mod tree;

pub(crate) use context::Frame;
pub use context::{EventCx, LayoutCx, NearPointer, PaintCx};
pub use element::{Element, Widget, WidgetExt};
pub use state::StateView;

use crate::{
    event::{
        Cursor, Event, Input, Key, KeyEvent, Modifiers, PointerButton, PointerKind, ScrollEvent,
        ScrollSource, Stylus, TouchEvent, TouchPhase,
    },
    scroll::{ScrollAlign, ScrollRequest, ScrollState, ScrollTarget},
    text_edit::CursorBlink,
    window::{WindowRequest, WindowState},
};
use context::{Effects, EventInfo, FocusRequest, Interaction, Pointer};
use element::{AnyMessage, Erased, Node, map_messages};
use state::{Animations, States};
use std::{
    collections::HashMap,
    marker::PhantomData,
    time::{Duration, Instant},
};
use thornyui::{Bounds, Glyphs, Scene, TextSystem, Theme, anim::Transition};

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

/// The most fingers a window tracks at once. Touchscreens report ten at most; further touch
/// points are ignored so a misbehaving device cannot grow the table without bound.
const MAX_TOUCHES: usize = 16;

/// A clipboard operation requested by a widget.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardRequest {
    /// Place `text` on the system clipboard.
    Copy(String),
    /// Read the system clipboard and deliver it as [`Input::Paste`] for this widget.
    Paste(WidgetId),
    /// Offer `text` as the primary selection, which a middle click pastes.
    SetPrimary(String),
    /// Read the primary selection and deliver it as [`Input::Paste`] for this widget.
    PastePrimary(WidgetId),
}

/// A count of children or rows as a coordinate, exact for any count a layout holds.
#[expect(
    clippy::cast_precision_loss,
    reason = "child counts stay far below f32's 2^24 exact integer range"
)]
pub(crate) const fn count(value: usize) -> f32 {
    value as f32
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

impl WidgetId {
    /// The hash the identities of this element's children start from.
    pub(crate) const fn raw(self) -> u64 {
        self.0
    }
}

/// Whether a widget consumed an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The widget acted on the event; it goes no further.
    Handled,
    /// The event passes on to the next handler and then the application.
    Ignored,
}

/// Input that no widget handled, for the application.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unhandled {
    /// A key press with no focused widget or one the focused widget ignored.
    Key(KeyEvent),
    /// Text an input method committed with nothing focused to take it.
    Text(String),
}

/// Which handler of a widget an event goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Capture,
    Target,
    Bubble,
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

/// A finger on the window and the widget its touch events go to.
#[derive(Clone, Copy, Debug)]
struct Touch {
    /// The widget under the finger when it went down.
    target: Option<WidgetId>,
    /// Whether a widget took the finger by handling its [`TouchPhase::Down`].
    owned: bool,
    last: (f32, f32),
}

/// A stylus in range of the window.
#[derive(Clone, Copy, Debug)]
struct StylusPointer {
    position: (f32, f32),
    info: Stylus,
}

/// One window's retained widget tree, interaction state and pending messages.
pub struct Ui<M> {
    root: Option<Node>,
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
    touches: HashMap<i32, Touch>,
    stylus: Option<StylusPointer>,
    modifiers: Modifiers,
    states: States,
    anims: Animations,
    fx: Effects,
    needs_layout: bool,
    /// Widgets whose layout animations this frame's layout advances.
    relayout: std::collections::HashSet<WidgetId>,
    /// Whether focus may sit in a subtree a modal layer now covers, to check after layout.
    check_focus: bool,
    reduce_motion: bool,
    cursor_blink: CursorBlink,
    last_now: Instant,
    scheduled_wake: Option<Instant>,
    /// When a widget asked, while painting, to be painted again.
    paint_wake: Option<Instant>,
    /// Where a moving pointer changes what the last paint drew.
    pointer_zones: Vec<Bounds>,
    message: PhantomData<fn() -> M>,
}

impl<M: 'static> Ui<M> {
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
            touches: HashMap::new(),
            stylus: None,
            modifiers: Modifiers::default(),
            states: States::default(),
            anims: Animations::default(),
            fx: Effects {
                repaint: true,
                ..Effects::default()
            },
            needs_layout: true,
            relayout: std::collections::HashSet::new(),
            check_focus: false,
            reduce_motion: false,
            cursor_blink: CursorBlink::default(),
            last_now: Instant::now(),
            scheduled_wake: None,
            paint_wake: None,
            pointer_zones: Vec::new(),
            message: PhantomData,
        }
    }

    /// Configures whether animations settle immediately: scrolling, bounces, layout animations
    /// and the values widgets animate.
    pub const fn set_reduce_motion(&mut self, reduce: bool) {
        self.reduce_motion = reduce;
    }

    /// Configures the text cursor blink cadence and idle timeout.
    pub fn set_cursor_blink(&mut self, blink: CursorBlink) {
        if self.cursor_blink != blink {
            self.cursor_blink = blink;
            self.scheduled_wake = self.next_blink_at(self.last_now);
            self.fx.repaint = true;
        }
    }

    /// The configured text cursor blink cadence.
    pub const fn cursor_blink(&self) -> CursorBlink {
        self.cursor_blink
    }

    /// Whether any widget has requested an animation frame or has an animated value that is
    /// still moving.
    pub fn is_animating(&self) -> bool {
        !self.fx.animating.is_empty() || !self.fx.relayout.is_empty() || self.fx.paint_animating
    }

    /// The next low-frequency deadline: the next text cursor blink flip, or the earliest
    /// animation frame a widget asked for with [`EventCx::request_animation_frame_at`].
    pub fn next_wake_at(&self, now: Instant) -> Option<Instant> {
        let widgets = self.fx.wakes.values().copied().chain(self.paint_wake).min();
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
        let node = self.find(id)?;
        node.widget
            .next_wake(StateView::new(&self.states, id), now, self.cursor_blink)
    }

    /// Advances low-frequency timers to `now`: a due cursor blink asks for a repaint, and
    /// widgets whose timed animation frame is due join the animating ones.
    ///
    /// Returns `true` when a repaint is needed.
    pub fn tick_wake_at(&mut self, now: Instant) -> bool {
        self.last_now = now;
        let animating = &mut self.fx.animating;
        let before = animating.len();
        self.fx.wakes.retain(|&id, &mut at| {
            let due = at <= now;
            if due {
                animating.insert(id);
            }
            !due
        });
        let woke = animating.len() != before;
        if self.paint_wake.is_some_and(|at| now >= at) {
            self.paint_wake = None;
            self.fx.repaint = true;
            return true;
        }
        if self.scheduled_wake.is_some_and(|at| now >= at) {
            self.fx.repaint = true;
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
    ///
    /// Siblings that share a [key](Element::key) are told apart by position and logged as a
    /// warning, so neither takes the other's state.
    pub fn set_root(&mut self, root: Element<M>) {
        let mut root = root.node;
        let mut mounted = tree::Mounted::default();
        tree::mount(&mut root, 0, 0, false, &self.states, &mut mounted);
        if mounted.duplicates > 0 {
            log::warn!(
                "{} elements share their identity with a sibling; give siblings unique keys",
                mounted.duplicates
            );
        }
        let seen = &mounted.seen;
        self.states.retain(seen);
        self.anims.retain(seen);
        self.fx.relayout.retain(|id| seen.contains(id));
        self.fx.ime_cursors.retain(|id, _| seen.contains(id));
        self.fx.arrange.retain(|id| seen.contains(id));
        self.fx.animating.retain(|id| seen.contains(id));
        self.fx.wakes.retain(|id, _| seen.contains(id));
        if self
            .scroll_latch
            .is_some_and(|latch| !seen.contains(&latch.target))
        {
            self.scroll_latch = None;
        }
        for touch in self.touches.values_mut() {
            touch.target = touch.target.filter(|id| seen.contains(id));
        }
        let interaction = &mut self.interaction;
        interaction.hover = interaction.hover.filter(|id| seen.contains(id));
        interaction.pressed = interaction.pressed.filter(|id| seen.contains(id));
        if interaction
            .focus
            .is_some_and(|id| seen.contains(&id) && !mounted.focusable.contains(&id))
        {
            // Still in the tree but covered by a modal layer: move it into the layer after
            // layout, when focus events can be delivered.
            self.check_focus = true;
        } else {
            interaction.focus = interaction.focus.filter(|id| seen.contains(id));
        }
        if interaction.pressed.is_none() {
            interaction.press_inside = false;
            self.press_button = None;
        }
        self.root = Some(root);
        self.needs_layout = true;
    }

    /// Whether the window should be painted again.
    pub fn needs_paint(&self) -> bool {
        self.fx.repaint || self.needs_layout || !self.fx.arrange.is_empty()
    }

    /// Lays the tree out to the window's size if anything changed since the last layout.
    pub fn layout(&mut self, text: &mut TextSystem) {
        if self.needs_layout || !self.relayout.is_empty() {
            let full = std::mem::take(&mut self.needs_layout);
            let relayout = std::mem::take(&mut self.relayout);
            self.fx.arrange.clear();
            self.fx.repaint = true;
            let Some(root) = self.root.as_mut() else {
                return;
            };
            if full {
                tree::forget_measurements(root);
            } else {
                // Only the animating widgets and their ancestors measure again.
                for id in relayout {
                    tree::forget_path(root, id);
                }
            }
            let mut cx = LayoutCx {
                text,
                theme: &self.theme,
                window: &self.window,
                states: &mut self.states,
                anims: &mut self.anims,
                fx: &mut self.fx,
                id: root.id,
                scale: self.scale,
                now: self.last_now,
                reduce_motion: self.reduce_motion,
                frame: Frame::default(),
            };
            root.measure(&mut cx, self.size);
            root.arrange(
                &mut cx,
                Bounds::new(0.0, 0.0, self.size.width, self.size.height),
            );
            self.refresh_hover(text);
        } else if !self.fx.arrange.is_empty() {
            let ids: Vec<WidgetId> = self.fx.arrange.drain().collect();
            self.fx.repaint = true;
            if let Some(root) = self.root.as_mut() {
                let mut cx = LayoutCx {
                    text,
                    theme: &self.theme,
                    window: &self.window,
                    states: &mut self.states,
                    anims: &mut self.anims,
                    fx: &mut self.fx,
                    id: root.id,
                    scale: self.scale,
                    now: self.last_now,
                    reduce_motion: self.reduce_motion,
                    frame: Frame::default(),
                };
                for &id in &ids {
                    if let Some(node) = tree::find_mut(root, id) {
                        let bounds = node.bounds;
                        cx.frame = node.frame;
                        node.arrange(&mut cx, bounds);
                    }
                }
                for id in ids {
                    tree::refresh_reach(root, id);
                }
            }
            self.refresh_hover(text);
        }
        if std::mem::take(&mut self.check_focus) {
            self.trap_focus(text);
        }
    }

    /// Moves focus out of a subtree that a modal layer covers, into the topmost layer's first
    /// Tab stop, or clears it when the layer has none.
    fn trap_focus(&mut self, text: &mut TextSystem) {
        let Some(focus) = self.interaction.focus else {
            return;
        };
        if self.is_live_focusable(focus) {
            return;
        }
        let order = self.focus_order();
        let now = self.last_now;
        self.set_focus(order.first().copied(), now, text);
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
            let target = tree::hit(root, x, y, &self.states);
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
        self.fx.repaint = true;
        if let Some(previous) = previous {
            self.dispatch_at(previous, &Event::PointerLeft, now, kind, text);
        }
    }

    /// Advances active widget animations to `now` and runs any resulting re-arrangement.
    ///
    /// Returns whether any widget requested a paint or arrangement.
    pub fn animate_at(&mut self, now: Instant, text: &mut TextSystem) -> bool {
        self.last_now = now;
        if !self.is_animating() {
            return false;
        }
        if std::mem::take(&mut self.fx.paint_animating) {
            self.fx.repaint = true;
        }
        // Layout animations that were moving at the last layout advance in this one.
        self.relayout.extend(self.fx.relayout.drain());
        self.layout(text);
        let ids: Vec<WidgetId> = self.fx.animating.drain().collect();
        for id in ids {
            self.fx.wakes.remove(&id);
            self.dispatch_at(
                id,
                &Event::AnimationFrame { now },
                now,
                PointerKind::Mouse,
                text,
            );
        }
        self.apply_focus_requests(now, text);
        self.layout(text);
        self.fx.repaint
    }

    /// Paints the tree into `scene`, laying it out first if needed.
    pub fn paint(&mut self, scene: &mut Scene, text: &mut TextSystem) {
        self.layout(text);
        self.fx.repaint = false;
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
            anims: &mut self.anims,
            id: root.id,
            bounds: root.bounds,
            now: self.last_now,
            reduce_motion: self.reduce_motion,
            cursor_blink: self.cursor_blink,
            repaint_at: None,
            animating: false,
            pointer_zones: Vec::new(),
        };
        root.paint(&mut cx);
        self.paint_wake = cx.repaint_at;
        self.fx.paint_animating = cx.animating;
        self.pointer_zones = cx.pointer_zones;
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
        if self.needs_layout || !self.relayout.is_empty() || !self.defers_arrange(&input) {
            self.layout(text);
        }
        let unhandled = self.route_input(input, now, text);
        self.apply_focus_requests(now, text);
        self.scheduled_wake = self.next_blink_at(now);
        unhandled
    }

    /// Whether `input` is a continuous drag or latched scroll step whose target is already known,
    /// so pending `request_arrange` updates can wait for the next frame instead of re-arranging
    /// the subtree on every motion event.
    fn defers_arrange(&self, input: &Input) -> bool {
        match input {
            Input::PointerMoved { .. } => {
                self.interaction.pressed.is_some() && self.press_kind == PointerKind::Mouse
            }
            Input::TouchMotion { .. } | Input::StylusMoved { .. } => {
                self.gesture.is_some() || self.interaction.pressed.is_some()
            }
            Input::Scroll { .. } => self.scroll_latch.is_some(),
            _ => false,
        }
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
                self.pointer_changed();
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
                ScrollEvent {
                    x: 0.0,
                    y: 0.0,
                    delta_x,
                    delta_y,
                    unit,
                    source,
                    stop_x,
                    stop_y,
                    time_ms,
                },
                now,
                text,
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
                let target = self.key_target();
                let event = Event::Text(committed);
                if self.route(target, &event, now, PointerKind::Mouse, text) == Status::Ignored {
                    let Event::Text(committed) = event else {
                        unreachable!("the event was built as text above");
                    };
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
                    self.route(
                        Some(id),
                        &Event::Paste(pasted),
                        now,
                        PointerKind::Mouse,
                        text,
                    );
                }
            }
            Input::WindowFocused(focused) => self.window_focused(focused, now, text),
            Input::Modifiers(modifiers) => self.modifiers = modifiers,
        }
        None
    }

    fn window_focused(&mut self, focused: bool, now: Instant, text: &mut TextSystem) {
        self.interaction.window_focused = focused;
        self.window.focused = focused;
        self.fx.repaint = true;
        if focused {
            if let Some(focus) = self.interaction.focus {
                self.dispatch_at(focus, &Event::FocusGained, now, PointerKind::Mouse, text);
            }
        } else {
            self.modifiers = Modifiers::default();
            self.scroll_latch = None;
            self.touch_cancel(now, text);
            self.cancel_gesture(now, text);
            self.cancel_press(now, text);
        }
    }

    fn route_touch_or_stylus(&mut self, input: &Input, now: Instant, text: &mut TextSystem) {
        match *input {
            Input::TouchDown { id, x, y, time_ms } => self.touch_down(id, x, y, time_ms, now, text),
            Input::TouchMotion { id, x, y, time_ms } => {
                self.touch_motion(id, x, y, time_ms, now, text);
            }
            Input::TouchUp { id, time_ms } => self.touch_up(id, time_ms, now, text),
            Input::TouchCancel => self.touch_cancel(now, text),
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
        self.pointer_changed();
        if let Some(latch) = self.scroll_latch
            && (x - latch.pointer.0).hypot(y - latch.pointer.1) > SCROLL_LATCH_MOVE_LIMIT
        {
            self.scroll_latch = None;
        }
        self.hover_moved(x, y, PointerKind::Mouse, now, text);
    }

    /// Shows the widgets where the mouse or the stylus is now, and paints again if that changes
    /// something near it.
    fn pointer_changed(&mut self) {
        let at = self.stylus.map(|stylus| stylus.position).or(self.pointer);
        let before = self.interaction.pointer;
        self.interaction.pointer = Pointer {
            at: at.or(before.at),
            over: at.is_some(),
        };
        let near = |(x, y)| self.pointer_zones.iter().any(|zone| zone.contains(x, y));
        if self.interaction.pointer != before
            && (at.is_some_and(near) || before.at.is_some_and(near))
        {
            self.fx.repaint = true;
        }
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
            self.route(Some(target), &Event::PointerMoved { x, y }, now, kind, text);
        }
    }

    fn scroll(&mut self, event: ScrollEvent, now: Instant, text: &mut TextSystem) {
        let (x, y) = self.pointer.unwrap_or((0.0, 0.0));
        // Shift turns a mouse wheel or other one-dimensional scroller sideways. Trackpads already
        // scroll along both axes, so their deltas pass through unchanged.
        let swap = self.modifiers.shift && event.source != ScrollSource::Finger;
        let event = ScrollEvent {
            x,
            y,
            delta_x: if swap { event.delta_y } else { event.delta_x },
            delta_y: if swap { event.delta_x } else { event.delta_y },
            stop_x: if swap { event.stop_y } else { event.stop_x },
            stop_y: if swap { event.stop_x } else { event.stop_y },
            ..event
        };
        let ended = event.source == ScrollSource::Finger && (event.stop_x || event.stop_y);
        let latched = self.scroll_latch.filter(|latch| {
            let valid_time = latch.source == ScrollSource::Finger
                || now.saturating_duration_since(latch.last_at) <= SCROLL_LATCH_TIMEOUT;
            let same_source = latch.source == event.source;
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
                if !ended {
                    self.scroll_latch = Some(ScrollLatch {
                        target: id,
                        source: event.source,
                        last_at: now,
                        pointer: (x, y),
                    });
                }
                break;
            }
        }
    }

    // Touch.

    fn touch_down(
        &mut self,
        id: i32,
        x: f32,
        y: f32,
        time_ms: u32,
        now: Instant,
        text: &mut TextSystem,
    ) {
        // A hand resting on the screen while a stylus is in range is not input.
        if self.stylus.is_some()
            || (self.touches.len() >= MAX_TOUCHES && !self.touches.contains_key(&id))
        {
            return;
        }
        let target = self
            .hit(x, y)
            .or_else(|| self.hit_path(x, y).last().copied());
        let event = Event::Touch(TouchEvent {
            id,
            phase: TouchPhase::Down,
            x,
            y,
            time_ms,
        });
        let owned = target.is_some_and(|target| {
            self.route(Some(target), &event, now, PointerKind::Touch, text) == Status::Handled
        });
        self.touches.insert(
            id,
            Touch {
                target,
                owned,
                last: (x, y),
            },
        );
        if !owned && self.gesture.is_none() {
            self.begin_gesture(GestureSource::Touch(id), x, y, time_ms, now, text);
        }
    }

    fn touch_motion(
        &mut self,
        id: i32,
        x: f32,
        y: f32,
        time_ms: u32,
        now: Instant,
        text: &mut TextSystem,
    ) {
        let Some(touch) = self.touches.get_mut(&id) else {
            return;
        };
        touch.last = (x, y);
        let touch = *touch;
        self.touch_event(touch, id, TouchPhase::Move, time_ms, now, text);
        if !touch.owned && self.gesture_from(GestureSource::Touch(id)) {
            self.gesture_motion(x, y, time_ms, now, text);
        }
    }

    fn touch_up(&mut self, id: i32, time_ms: u32, now: Instant, text: &mut TextSystem) {
        let Some(touch) = self.touches.remove(&id) else {
            return;
        };
        self.touch_event(touch, id, TouchPhase::Up, time_ms, now, text);
        if !touch.owned && self.gesture_from(GestureSource::Touch(id)) {
            self.end_gesture(time_ms, now, text);
        }
    }

    fn touch_cancel(&mut self, now: Instant, text: &mut TextSystem) {
        let touches: Vec<(i32, Touch)> = self.touches.drain().collect();
        for (id, touch) in touches {
            self.touch_event(touch, id, TouchPhase::Cancel, 0, now, text);
        }
        if self
            .gesture
            .as_ref()
            .is_some_and(|g| g.source.kind() == PointerKind::Touch)
        {
            self.cancel_gesture(now, text);
        }
    }

    /// Sends a finger's [`Event::Touch`] to the widget that took it, or routes it to the widget
    /// it went down on.
    fn touch_event(
        &mut self,
        touch: Touch,
        id: i32,
        phase: TouchPhase,
        time_ms: u32,
        now: Instant,
        text: &mut TextSystem,
    ) {
        let Some(target) = touch.target else {
            return;
        };
        let (x, y) = touch.last;
        let event = Event::Touch(TouchEvent {
            id,
            phase,
            x,
            y,
            time_ms,
        });
        if touch.owned {
            self.dispatch_at(target, &event, now, PointerKind::Touch, text);
        } else {
            self.route(Some(target), &event, now, PointerKind::Touch, text);
        }
    }

    // Stylus.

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
        self.pointer_changed();
        if entering && !self.touches.is_empty() {
            // Palm rejection: the hand holding the stylus rests on the screen.
            self.touch_cancel(now, text);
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
        self.pointer_changed();
        let target = self.pointer.and_then(|pointer| self.hit_at(pointer));
        self.set_hover(target, PointerKind::Stylus, now, text);
    }

    // Drag gestures of the first finger and the stylus tip.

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
            let flinging = self.find(widget_id).is_some_and(|node| {
                node.widget
                    .is_flinging(StateView::new(&self.states, widget_id))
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
                .is_some_and(|node| node.bounds.contains(x, y));
            if inside != self.interaction.press_inside {
                self.interaction.press_inside = inside;
                self.fx.repaint = true;
            }
            self.route(
                Some(pressed),
                &Event::PointerMoved { x, y },
                now,
                kind,
                text,
            );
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

    // Presses.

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
            self.find(id)
                .is_some_and(|node| !node.widget.focusable() && node.widget.retains_focus())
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
        self.fx.repaint = true;
        let event = Event::PointerPressed {
            x,
            y,
            button,
            clicks,
        };
        // An ancestor that captures or bubbles the press holds it in the target's place, and
        // the release goes to it.
        if let Some(holder) = self.route_by(Some(target), &event, now, kind, text)
            && holder != target
            && self.interaction.pressed == Some(target)
        {
            self.interaction.pressed = Some(holder);
            self.interaction.press_inside = true;
        }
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
            self.fx.repaint = true;
            self.route(
                Some(pressed),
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
            self.fx.repaint = true;
            self.dispatch_at(
                pressed,
                &Event::PointerCancelled,
                now,
                self.press_kind,
                text,
            );
        }
    }

    // Keyboard.

    /// Where key and text events go: the focused widget, or else the innermost container of a
    /// modal layer, or else the root, so containers can still take shortcuts.
    fn key_target(&self) -> Option<WidgetId> {
        if let Some(focus) = self.interaction.focus {
            return Some(focus);
        }
        let mut node = self.root.as_ref()?;
        let mut target = node.id;
        loop {
            let first_live = node.widget.inert_children();
            if first_live > 0 {
                target = node.id;
            }
            // Follow the topmost live child, where a modal layer would sit.
            match (first_live..node.widget.child_count())
                .rev()
                .find_map(|index| node.widget.child(index))
            {
                Some(child) => node = child,
                None => return Some(target),
            }
        }
    }

    fn key(&mut self, event: KeyEvent, now: Instant, text: &mut TextSystem) -> Option<Unhandled> {
        self.modifiers = event.modifiers;
        let target = self.key_target();
        if !event.pressed {
            if let Some(focus) = self.interaction.focus {
                self.dispatch_at(focus, &Event::Key(event), now, PointerKind::Mouse, text);
            }
            return None;
        }
        let typed = event.typed_text().map(str::to_owned);
        let event = Event::Key(event);
        if self.route(target, &event, now, PointerKind::Mouse, text) == Status::Handled {
            return None;
        }
        if let Some(typed) = typed
            && self.interaction.focus.is_some()
            && self.route(target, &Event::Text(typed), now, PointerKind::Mouse, text)
                == Status::Handled
        {
            return None;
        }
        let Event::Key(event) = event else {
            unreachable!("the event was built as a key above");
        };
        if event.key == Key::Tab && !event.modifiers.command() {
            self.move_focus_at(!event.modifiers.shift, now, text);
            return None;
        }
        Some(Unhandled::Key(event))
    }

    /// Moves keyboard focus to the next tab-stop element in tree order, or the previous one
    /// when `forward` is false, wrapping around. Elements under a modal layer are skipped.
    pub fn move_focus(&mut self, forward: bool, text: &mut TextSystem) {
        self.move_focus_at(forward, Instant::now(), text);
    }

    fn focus_order(&self) -> Vec<WidgetId> {
        let mut order = Vec::new();
        if let Some(root) = &self.root {
            tree::focus_order(root, &mut order);
        }
        order
    }

    fn move_focus_at(&mut self, forward: bool, now: Instant, text: &mut TextSystem) {
        let order = self.focus_order();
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
        self.fx.repaint = true;
        self.set_focus(Some(order[next]), now, text);
        self.reveal(order[next], now, text);
    }

    /// Scrolls each scroll container around `id`, innermost first, so the element shows. Laying
    /// out after each container lets the next one see where the element ended up.
    fn reveal(&mut self, id: WidgetId, now: Instant, text: &mut TextSystem) {
        let mut path = self.path_to(id);
        path.pop();
        for container in path.into_iter().rev() {
            self.layout(text);
            let Some(target) = self.find(id).map(|node| node.bounds) else {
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
        self.fx.repaint = true;
        if let Some(previous) = previous {
            self.dispatch_at(previous, &Event::FocusLost, now, PointerKind::Mouse, text);
        }
        if let Some(focus) = focus {
            self.dispatch_at(focus, &Event::FocusGained, now, PointerKind::Mouse, text);
        }
    }

    /// Carries out the focus changes widgets asked for while handling events.
    fn apply_focus_requests(&mut self, now: Instant, text: &mut TextSystem) {
        let requests = std::mem::take(&mut self.fx.focus);
        for request in requests {
            match request {
                FocusRequest::Take(id) => {
                    if self.focus_order().contains(&id) || self.is_live_focusable(id) {
                        self.set_focus(Some(id), now, text);
                    }
                }
                FocusRequest::Release(id) => {
                    if self.interaction.focus == Some(id) {
                        self.set_focus(None, now, text);
                    }
                }
            }
        }
    }

    // Commands from the host.

    /// Focuses the element named `name` as if Tab had reached it: it shows its keyboard focus and
    /// scroll containers around it scroll it into view. Returns whether the element exists and
    /// can take focus; elements under a modal layer cannot.
    pub fn focus_named(&mut self, name: &str, text: &mut TextSystem) -> bool {
        self.layout(text);
        let Some(id) = self.find_named(name).map(|(id, _)| id) else {
            return false;
        };
        if !self.is_live_focusable(id) {
            return false;
        }
        let now = self.last_now;
        self.interaction.focus_visible = true;
        self.set_focus(Some(id), now, text);
        self.reveal(id, now, text);
        true
    }

    /// Clears keyboard focus.
    pub fn clear_focus(&mut self, text: &mut TextSystem) {
        let now = self.last_now;
        self.set_focus(None, now, text);
    }

    /// Scrolls every scroll container around the element named `name` so it shows. Returns
    /// whether the element exists.
    pub fn reveal_named(&mut self, name: &str, text: &mut TextSystem) -> bool {
        self.layout(text);
        let Some(id) = self.find_named(name).map(|(id, _)| id) else {
            return false;
        };
        let now = self.last_now;
        self.reveal(id, now, text);
        true
    }

    /// Scrolls the scroll container named `name` to `x` and `y`, offsets from the start of its
    /// content, with `transition`; `None` leaves an axis where it is. Returns whether the
    /// container exists and moves.
    pub fn scroll_to(
        &mut self,
        name: &str,
        (x, y): (Option<f32>, Option<f32>),
        transition: &Transition,
        text: &mut TextSystem,
    ) -> bool {
        self.layout(text);
        let Some(id) = self.find_named(name).map(|(id, _)| id) else {
            return false;
        };
        let request = ScrollRequest {
            target: ScrollTarget::Offset { x, y },
            transition: transition.clone(),
        };
        let now = self.last_now;
        let status = self.dispatch_at(id, &Event::ScrollTo(request), now, PointerKind::Mouse, text);
        self.layout(text);
        status == Status::Handled
    }

    /// Scrolls every scroll container around the element named `name`, innermost first, so the
    /// element shows where `align` asks, with `transition`, like CSS `scrollIntoView`. Returns
    /// whether the element exists.
    ///
    /// Each container aims for where the element will be once the containers inside it arrive,
    /// so nested containers move at the same time.
    pub fn scroll_into_view(
        &mut self,
        name: &str,
        align: ScrollAlign,
        transition: &Transition,
        text: &mut TextSystem,
    ) -> bool {
        self.layout(text);
        let Some(id) = self.find_named(name).map(|(id, _)| id) else {
            return false;
        };
        let now = self.last_now;
        let mut path = self.path_to(id);
        path.pop();
        // How far the containers already asked will move the element once they arrive.
        let mut pending = (0.0, 0.0);
        for container in path.into_iter().rev() {
            let Some(bounds) = self.find(id).map(|node| node.bounds) else {
                break;
            };
            let before = self.scroll_target(container);
            let request = ScrollRequest {
                target: ScrollTarget::Show {
                    bounds: Bounds::new(
                        bounds.x - pending.0,
                        bounds.y - pending.1,
                        bounds.width,
                        bounds.height,
                    ),
                    align,
                },
                transition: transition.clone(),
            };
            self.dispatch_at(
                container,
                &Event::ScrollTo(request),
                now,
                PointerKind::Mouse,
                text,
            );
            if let (Some(before), Some(after)) = (before, self.scroll_target(container)) {
                pending.0 += after.0 - before.0;
                pending.1 += after.1 - before.1;
            }
        }
        self.layout(text);
        true
    }

    /// Where the scroll container `id` is heading, if it keeps a [`ScrollState`].
    fn scroll_target(&self, id: WidgetId) -> Option<(f32, f32)> {
        self.states.get::<ScrollState>(id).map(ScrollState::target)
    }

    // Delivery.

    /// Delivers `event` to `target` in all three phases; see the [module docs](self).
    ///
    /// With no target, the event still passes the root's capture and bubble handlers.
    fn route(
        &mut self,
        target: Option<WidgetId>,
        event: &Event,
        now: Instant,
        kind: PointerKind,
        text: &mut TextSystem,
    ) -> Status {
        match self.route_by(target, event, now, kind, text) {
            Some(_) => Status::Handled,
            None => Status::Ignored,
        }
    }

    /// [`Ui::route`], returning the widget that handled the event.
    fn route_by(
        &mut self,
        target: Option<WidgetId>,
        event: &Event,
        now: Instant,
        kind: PointerKind,
        text: &mut TextSystem,
    ) -> Option<WidgetId> {
        let target = target.or_else(|| self.root.as_ref().map(|root| root.id))?;
        let path = self.path_to(target);
        let last = path.len().checked_sub(1)?;
        for depth in 0..last {
            let path = &path[..=depth];
            if self.deliver(path, target, Phase::Capture, event, now, kind, text) == Status::Handled
            {
                return path.last().copied();
            }
        }
        if self.deliver(&path, target, Phase::Target, event, now, kind, text) == Status::Handled {
            return Some(target);
        }
        for depth in (0..last).rev() {
            let path = &path[..=depth];
            if self.deliver(path, target, Phase::Bubble, event, now, kind, text) == Status::Handled
            {
                return path.last().copied();
            }
        }
        None
    }

    /// Delivers `event` to the widget `id` alone, as its target.
    fn dispatch_at(
        &mut self,
        id: WidgetId,
        event: &Event,
        now: Instant,
        kind: PointerKind,
        text: &mut TextSystem,
    ) -> Status {
        let path = self.path_to(id);
        if path.is_empty() {
            return Status::Ignored;
        }
        self.deliver(&path, id, Phase::Target, event, now, kind, text)
    }

    /// Calls the `phase` handler of the widget at the end of `path` and turns the messages it
    /// sends into the root's message type.
    #[expect(
        clippy::too_many_arguments,
        reason = "the delivery's path, phase and event context"
    )]
    fn deliver(
        &mut self,
        path: &[WidgetId],
        target: WidgetId,
        phase: Phase,
        event: &Event,
        now: Instant,
        kind: PointerKind,
        text: &mut TextSystem,
    ) -> Status {
        let Some(root) = self.root.as_mut() else {
            return Status::Ignored;
        };
        let mut mappers = Vec::new();
        let Some(node) = tree::follow_mut(root, path, &mut mappers) else {
            return Status::Ignored;
        };
        let id = node.id;
        let (messages, requests) = (self.fx.messages.len(), self.fx.requests.len());
        let mut captured = false;
        let mut cx = EventCx::<Erased> {
            fx: &mut self.fx,
            states: &mut self.states,
            text,
            theme: &self.theme,
            window: &self.window,
            info: EventInfo {
                id,
                target,
                bounds: node.bounds,
                modifiers: self.modifiers,
                has_focus: self.interaction.focus == Some(id),
                pointer_kind: kind,
                stylus: self
                    .stylus
                    .filter(|_| kind == PointerKind::Stylus)
                    .map(|stylus| stylus.info),
                now,
                scale: self.scale,
                reduce_motion: self.reduce_motion,
            },
            drag_captured: &mut captured,
            message: PhantomData,
        };
        let status = match phase {
            Phase::Capture => node.widget.capture(&mut cx, event),
            Phase::Target => node.widget.event(&mut cx, event),
            Phase::Bubble => node.widget.bubble(&mut cx, event),
        };
        map_messages(&mut self.fx.messages[messages..], &mappers);
        if captured && let Some(gesture) = &mut self.gesture {
            gesture.captured = true;
        }
        // A move or resize carries the window along with the pointer, so the next press lands
        // where the last one did without being a double click.
        if self.fx.requests[requests..]
            .iter()
            .any(|request| matches!(request, WindowRequest::Drag | WindowRequest::Resize(_)))
        {
            self.last_click = None;
        }
        status
    }

    // Lookups.

    fn hit(&self, x: f32, y: f32) -> Option<WidgetId> {
        self.root
            .as_ref()
            .and_then(|root| tree::hit(root, x, y, &self.states))
    }

    fn hit_at(&self, (x, y): (f32, f32)) -> Option<WidgetId> {
        self.hit(x, y)
    }

    fn hit_path(&self, x: f32, y: f32) -> Vec<WidgetId> {
        let mut path = Vec::new();
        if let Some(root) = &self.root {
            tree::hit_path(root, x, y, &mut path);
        }
        path
    }

    fn path_to(&self, id: WidgetId) -> Vec<WidgetId> {
        let mut path = Vec::new();
        if let Some(root) = &self.root {
            tree::path_to(root, id, &mut path);
        }
        path
    }

    fn is_focusable(&self, id: WidgetId) -> bool {
        self.find(id).is_some_and(|node| node.widget.focusable())
    }

    /// Whether `id` can take focus: focusable, and not under a modal layer.
    fn is_live_focusable(&self, id: WidgetId) -> bool {
        let Some(root) = &self.root else {
            return false;
        };
        let mut mounted = tree::Mounted::default();
        live_focusable(root, false, &mut mounted);
        mounted.focusable.contains(&id)
    }

    fn find(&self, id: WidgetId) -> Option<&Node> {
        self.root.as_ref().and_then(|root| tree::find(root, id))
    }

    // What the host collects.

    /// The messages widgets emitted since the last call, oldest first.
    #[expect(
        clippy::missing_panics_doc,
        reason = "a tree of Element<M> only sends M to its root, so the downcast holds"
    )]
    pub fn take_messages(&mut self) -> Vec<M> {
        std::mem::take(&mut self.fx.messages)
            .into_iter()
            .map(|message: AnyMessage| {
                *message
                    .downcast::<M>()
                    .expect("every message reaching the root has the root's type")
            })
            .collect()
    }

    /// The window requests widgets asked for since the last call, oldest first.
    pub fn take_window_requests(&mut self) -> Vec<WindowRequest> {
        std::mem::take(&mut self.fx.requests)
    }

    /// The clipboard requests widgets emitted since the last call, oldest first.
    pub fn take_clipboard_requests(&mut self) -> Vec<ClipboardRequest> {
        std::mem::take(&mut self.fx.clipboard)
    }

    /// The most recently copied text recorded locally in this [`Ui`].
    pub fn local_clipboard(&self) -> Option<&str> {
        self.fx.local_clipboard.as_deref()
    }

    /// The pointer image for the element under or holding the pointer.
    pub fn cursor(&self) -> Cursor {
        self.interaction
            .pressed
            .or(self.interaction.hover)
            .and_then(|id| self.find(id))
            .map_or(Cursor::Default, |node| node.widget.cursor())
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
        let (node, clip) = tree::find_with_clip(root, id, Bounds::EVERYTHING)?;
        if !node.widget.accepts_text() {
            return None;
        }
        let rect = if let Some(&local) = self.fx.ime_cursors.get(&id) {
            Bounds::new(
                node.bounds.x + local.x,
                node.bounds.y + local.y,
                local.width,
                local.height,
            )
        } else {
            node.bounds
        };
        let visible = rect.intersect(clip);
        (!visible.is_empty()).then_some(visible)
    }

    /// Whether the currently focused widget edits multi-line text.
    pub fn ime_multiline(&self) -> bool {
        self.interaction
            .focus
            .and_then(|id| self.find(id))
            .is_some_and(|node| node.widget.accepts_multiline_text())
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
        self.states.get(id)
    }

    /// The identity and bounds of the element with automation name `name`.
    pub fn find_named(&self, name: &str) -> Option<(WidgetId, Bounds)> {
        let root = self.root.as_ref()?;
        tree::find_named(root, name).map(|node| (node.id, node.bounds))
    }

    /// The visible bounds of the element with automation name `name`, intersected with ancestor
    /// clipping viewports.
    pub fn visible_bounds(&self, name: &str) -> Option<Bounds> {
        let root = self.root.as_ref()?;
        let (id, _) = self.find_named(name)?;
        let (node, clip) = tree::find_with_clip(root, id, Bounds::EVERYTHING)?;
        Some(node.bounds.intersect(clip))
    }

    /// Every named element and its bounds, in tree order.
    pub fn named(&self) -> Vec<(String, Bounds)> {
        let mut named = Vec::new();
        if let Some(root) = &self.root {
            tree::visit(root, &mut |node| {
                if let Some(name) = &node.name {
                    named.push((name.clone(), node.bounds));
                }
            });
        }
        named
    }
}

/// Collects the focusable widgets under `node` that no modal layer covers.
fn live_focusable(node: &Node, inert: bool, out: &mut tree::Mounted) {
    if inert {
        return;
    }
    if node.widget.focusable() {
        out.focusable.insert(node.id);
    }
    let first_live = node.widget.inert_children();
    for index in 0..node.widget.child_count() {
        if let Some(child) = node.widget.child(index) {
            live_focusable(child, index < first_live, out);
        }
    }
}
