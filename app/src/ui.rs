//! The retained widget tree: identity, layout, painting and input routing.
//!
//! An application's `view` builds a fresh tree of [`Element`]s whenever its state changes.
//! [`Ui`] gives each element an identity from its position in the tree, or from an explicit
//! [`Element::key`], so hover, press, focus and per-widget state such as a text caret survive the
//! rebuild. State whose element disappears is dropped.
use crate::{
    event::{Cursor, Event, Input, Key, KeyEvent, Modifiers, PointerButton},
    window::{WindowAction, WindowState},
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
    measured: Option<(Size, Size)>,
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
            measured: None,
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
        if let Some((proposal, size)) = self.measured
            && proposal == available
        {
            return size;
        }
        let size = self.widget.measure(cx, available);
        self.measured = Some((available, size));
        size
    }

    /// Places the element at `bounds`.
    pub fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.bounds = bounds;
        self.widget.arrange(cx, bounds);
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
}

#[derive(Clone, Copy, Debug, Default)]
struct Interaction {
    hover: Option<WidgetId>,
    pressed: Option<WidgetId>,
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

    /// Whether the element holds a press and the pointer is still over it.
    pub fn is_pressed(&self) -> bool {
        self.interaction.pressed == Some(self.id) && self.interaction.hover == Some(self.id)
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
}

/// What event handling code may use, for the element receiving the event.
pub struct EventCx<'a, M> {
    messages: &'a mut Vec<M>,
    actions: &'a mut Vec<WindowAction>,
    text: &'a mut TextSystem,
    theme: &'a Theme,
    window: &'a WindowState,
    states: &'a mut States,
    repaint: &'a mut bool,
    id: WidgetId,
    bounds: Bounds,
    modifiers: Modifiers,
    has_focus: bool,
}

impl<'a, M> EventCx<'a, M> {
    /// Sends `message` to the application's `update`.
    pub fn emit(&mut self, message: M) {
        self.messages.push(message);
        *self.repaint = true;
    }

    /// Asks for the window to be painted again, after a change only the widget's state shows.
    pub fn request_paint(&mut self) {
        *self.repaint = true;
    }

    /// Asks the window system to act on the window, for example to start moving it while the
    /// pointer button that pressed this widget is held.
    pub fn window_action(&mut self, action: WindowAction) {
        self.actions.push(action);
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
    last_click: Option<Click>,
    modifiers: Modifiers,
    states: States,
    messages: Vec<M>,
    actions: Vec<WindowAction>,
    needs_layout: bool,
    needs_paint: bool,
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
            last_click: None,
            modifiers: Modifiers::default(),
            states: States::new(),
            messages: Vec::new(),
            actions: Vec::new(),
            needs_layout: true,
            needs_paint: true,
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
        let interaction = &mut self.interaction;
        interaction.hover = interaction.hover.filter(|id| seen.contains(id));
        interaction.pressed = interaction.pressed.filter(|id| seen.contains(id));
        interaction.focus = interaction.focus.filter(|id| focusable.contains(id));
        if interaction.pressed.is_none() {
            self.press_button = None;
        }
        self.root = Some(root);
        self.needs_layout = true;
    }

    /// Whether the window should be painted again.
    pub const fn needs_paint(&self) -> bool {
        self.needs_paint || self.needs_layout
    }

    /// Lays the tree out to the window's size if anything changed since the last layout.
    pub fn layout(&mut self, text: &mut TextSystem) {
        if !self.needs_layout {
            return;
        }
        self.needs_layout = false;
        self.needs_paint = true;
        let Some(root) = self.root.as_mut() else {
            return;
        };
        forget_measurements(root);
        let mut cx = LayoutCx {
            text,
            theme: &self.theme,
            window: &self.window,
            scale: self.scale,
        };
        root.measure(&mut cx, self.size);
        root.arrange(
            &mut cx,
            Bounds::new(0.0, 0.0, self.size.width, self.size.height),
        );
        if let Some((x, y)) = self.pointer {
            self.interaction.hover = hit(root, x, y);
        }
    }

    /// Paints the tree into `scene`, laying it out first if needed.
    pub fn paint(&mut self, scene: &mut Scene, text: &mut TextSystem) {
        self.layout(text);
        self.needs_paint = false;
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
        };
        root.paint(&mut cx);
    }

    /// Routes `input` to widgets and returns what none of them handled.
    ///
    /// Messages the widgets emit wait in [`Ui::take_messages`], and their requests of the window
    /// in [`Ui::take_window_actions`].
    pub fn input(&mut self, input: Input, text: &mut TextSystem) -> Option<Unhandled> {
        self.input_at(input, Instant::now(), text)
    }

    /// [`Ui::input`] for input that happened at `now`, which decides whether presses count as
    /// double clicks.
    pub fn input_at(
        &mut self,
        input: Input,
        now: Instant,
        text: &mut TextSystem,
    ) -> Option<Unhandled> {
        self.layout(text);
        match input {
            Input::PointerMoved { x, y } => {
                self.pointer = Some((x, y));
                let target = self.hit(x, y);
                if target != self.interaction.hover {
                    self.interaction.hover = target;
                    self.needs_paint = true;
                }
                if let Some(target) = self.interaction.pressed.or(target) {
                    self.dispatch(target, &Event::PointerMoved { x, y }, text);
                }
            }
            Input::PointerLeft => {
                self.pointer = None;
                if self.interaction.hover.take().is_some() {
                    self.needs_paint = true;
                }
                self.cancel_press(text);
            }
            Input::PointerButton {
                button,
                pressed: true,
            } => self.press(button, now, text),
            Input::PointerButton {
                button,
                pressed: false,
            } => self.release(button, text),
            Input::Key(event) => return self.key(event, text),
            Input::Commit(committed) => {
                let handled = self.interaction.focus.is_some_and(|focus| {
                    self.dispatch(focus, &Event::Text(committed.clone()), text) == Status::Handled
                });
                if !handled {
                    return Some(Unhandled::Text(committed));
                }
            }
            Input::Preedit(preedit) => {
                if let Some(focus) = self.interaction.focus {
                    self.dispatch(focus, &Event::Preedit(preedit), text);
                }
            }
            Input::WindowFocused(focused) => {
                self.interaction.window_focused = focused;
                self.window.focused = focused;
                self.needs_paint = true;
                if !focused {
                    self.modifiers = Modifiers::default();
                    self.cancel_press(text);
                }
            }
            Input::Modifiers(modifiers) => self.modifiers = modifiers,
        }
        None
    }

    fn press(&mut self, button: PointerButton, now: Instant, text: &mut TextSystem) {
        let Some((x, y)) = self.pointer else {
            return;
        };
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
            self.set_focus(focus, text);
        }
        let Some(target) = target else {
            self.last_click = None;
            return;
        };
        let clicks = match self.last_click {
            Some(last)
                if last.target == target
                    && last.button == button
                    && now.saturating_duration_since(last.at) <= MULTI_CLICK_INTERVAL
                    && (x - last.x).hypot(y - last.y) <= MULTI_CLICK_DISTANCE =>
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
        self.press_button = Some(button);
        self.needs_paint = true;
        let event = Event::PointerPressed {
            x,
            y,
            button,
            clicks,
        };
        self.dispatch(target, &event, text);
    }

    fn release(&mut self, button: PointerButton, text: &mut TextSystem) {
        if self.press_button != Some(button) {
            return;
        }
        self.press_button = None;
        if let Some(pressed) = self.interaction.pressed.take() {
            self.needs_paint = true;
            let (x, y) = self.pointer.unwrap_or((f32::NAN, f32::NAN));
            self.dispatch(pressed, &Event::PointerReleased { x, y, button }, text);
        }
    }

    fn cancel_press(&mut self, text: &mut TextSystem) {
        self.press_button = None;
        if let Some(pressed) = self.interaction.pressed.take() {
            self.needs_paint = true;
            self.dispatch(pressed, &Event::PointerCancelled, text);
        }
    }

    fn key(&mut self, event: KeyEvent, text: &mut TextSystem) -> Option<Unhandled> {
        self.modifiers = event.modifiers;
        let focus = self.interaction.focus;
        if !event.pressed {
            if let Some(focus) = focus {
                self.dispatch(focus, &Event::Key(event), text);
            }
            return None;
        }
        if let Some(focus) = focus {
            if self.dispatch(focus, &Event::Key(event.clone()), text) == Status::Handled {
                return None;
            }
            if let Some(typed) = event.typed_text()
                && self.dispatch(focus, &Event::Text(typed.to_owned()), text) == Status::Handled
            {
                return None;
            }
        }
        if event.key == Key::Tab && !event.modifiers.command() {
            self.move_focus(!event.modifiers.shift, text);
            return None;
        }
        Some(Unhandled::Key(event))
    }

    /// Moves keyboard focus to the next focusable element in tree order, or the previous one
    /// when `forward` is false, wrapping around.
    pub fn move_focus(&mut self, forward: bool, text: &mut TextSystem) {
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
        self.set_focus(Some(order[next]), text);
    }

    fn set_focus(&mut self, focus: Option<WidgetId>, text: &mut TextSystem) {
        let previous = self.interaction.focus;
        if previous == focus {
            return;
        }
        self.interaction.focus = focus;
        self.needs_paint = true;
        if let Some(previous) = previous {
            self.dispatch(previous, &Event::FocusLost, text);
        }
        if let Some(focus) = focus {
            self.dispatch(focus, &Event::FocusGained, text);
        }
    }

    fn dispatch(&mut self, id: WidgetId, event: &Event, text: &mut TextSystem) -> Status {
        let Some(element) = self.root.as_mut().and_then(|root| find_mut(root, id)) else {
            return Status::Ignored;
        };
        let actions = self.actions.len();
        let mut cx = EventCx {
            messages: &mut self.messages,
            actions: &mut self.actions,
            text,
            theme: &self.theme,
            window: &self.window,
            states: &mut self.states,
            repaint: &mut self.needs_paint,
            id,
            bounds: element.bounds,
            modifiers: self.modifiers,
            has_focus: self.interaction.focus == Some(id),
        };
        let status = element.widget.event(&mut cx, event);
        // A move or resize carries the window along with the pointer, so the next press lands
        // where the last one did without being a double click.
        if self.actions[actions..]
            .iter()
            .any(|action| matches!(action, WindowAction::Drag | WindowAction::Resize(_)))
        {
            self.last_click = None;
        }
        status
    }

    fn hit(&self, x: f32, y: f32) -> Option<WidgetId> {
        self.root.as_ref().and_then(|root| hit(root, x, y))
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

    /// The window actions widgets asked for since the last call, oldest first.
    pub fn take_window_actions(&mut self) -> Vec<WindowAction> {
        std::mem::take(&mut self.actions)
    }

    /// The pointer image for the element under or holding the pointer.
    pub fn cursor(&self) -> Cursor {
        self.interaction
            .pressed
            .or(self.interaction.hover)
            .and_then(|id| self.find(id))
            .map_or(Cursor::Default, |element| element.widget.cursor())
    }

    /// The focused element's bounds when it edits text in a focused window, where an input
    /// method should place its candidate window.
    pub fn ime_area(&self) -> Option<Bounds> {
        if !self.interaction.window_focused {
            return None;
        }
        self.interaction
            .focus
            .and_then(|id| self.find(id))
            .filter(|element| element.widget.accepts_text())
            .map(|element| element.bounds)
    }

    /// The focused element.
    pub const fn focus(&self) -> Option<WidgetId> {
        self.interaction.focus
    }

    /// The element under the pointer.
    pub const fn hover(&self) -> Option<WidgetId> {
        self.interaction.hover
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
    element.measured = None;
    for child in element.widget.children_mut() {
        forget_measurements(child);
    }
}

fn hit<M>(element: &Element<M>, x: f32, y: f32) -> Option<WidgetId> {
    if !element.bounds.contains(x, y) {
        return None;
    }
    element
        .widget
        .children()
        .iter()
        .rev()
        .find_map(|child| hit(child, x, y))
        .or_else(|| element.widget.interactive().then_some(element.id))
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

fn focus_order<M>(element: &Element<M>, order: &mut Vec<WidgetId>) {
    visit(element, &mut |element| {
        if element.widget.focusable() {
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
