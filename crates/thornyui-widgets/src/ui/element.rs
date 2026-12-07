//! Elements: widgets placed in the tree, and the type-erased nodes the [`Ui`](super::Ui) walks.
//!
//! [`Widget<M>`] is what widget authors implement, typed by the message `M` their callbacks
//! produce. The tree itself is message-agnostic: every [`Element<M>`] wraps a [`Node`] whose
//! widget sits behind the object-safe [`AnyWidget`], and messages travel as boxed [`Any`]s until
//! [`Ui::take_messages`](super::Ui::take_messages) turns them back into `M`. That is what lets
//! [`Element::map`] put a subtree with its own message type inside another.
use super::{
    Axis, Size, Status, WidgetId,
    context::{EventCx, Frame, LayoutCx, PaintCx},
    state::StateView,
};
use crate::{event::Cursor, event::Event, text_edit::CursorBlink};
use std::{
    any::Any,
    hash::{DefaultHasher, Hash, Hasher},
    marker::PhantomData,
    rc::Rc,
    time::Instant,
};
use thornyui::Bounds;

/// A message on its way from a widget to the application, before [`Element::map`] functions
/// and [`Ui::take_messages`](super::Ui::take_messages) give it its final type.
pub(crate) type AnyMessage = Box<dyn Any>;

/// Turns the messages of a mapped subtree into its parent's messages.
pub(crate) type Mapper = Rc<dyn Fn(AnyMessage) -> AnyMessage>;

/// The message type of type-erased widget calls. Never constructed.
pub(crate) enum Erased {}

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

    /// Runs on every rebuild just before the [`Ui`](super::Ui) gives the children their
    /// identities, with the state this widget kept from the last tree. Widgets that build their
    /// children lazily, such as [`virtual_list`](crate::widgets::virtual_list), build the ones
    /// they showed last time here, so those keep their state.
    fn mount(&mut self, state: StateView<'_>) {
        let _ = state;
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

    /// Reacts to `event` as its target. Pointer events arrive while the pointer is over an
    /// [interactive](Widget::interactive) widget or held by it, and keyboard events while the
    /// widget has focus.
    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let _ = (cx, event);
        Status::Ignored
    }

    /// Sees a pointer, touch, key or text event on its way down to a descendant, before the
    /// target does. Returning [`Status::Handled`] stops it there, so a container can take
    /// shortcuts or clicks from its children. [`EventCx::target`] says which descendant the
    /// event was meant for.
    fn capture(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let _ = (cx, event);
        Status::Ignored
    }

    /// Sees a pointer, touch, key or text event that a descendant left unhandled, on its way
    /// back up to the application, innermost ancestor first. Returning [`Status::Handled`]
    /// stops it there.
    fn bubble(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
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

    /// Whether the widget gives up space along `axis` when its parent stack is too small for
    /// every child, and how much compared to its siblings. Zero, the default, keeps its measured
    /// size; text that wraps or truncates returns one.
    fn shrink(&self, axis: Axis) -> f32 {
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

    /// The rectangle this widget clips its children to, if any.
    ///
    /// Defaults to `bounds` when [`Widget::clips_children`] is `true`, and `None` otherwise.
    /// Widgets whose clip is conditional or differs from their layout bounds, such as a
    /// collapsing [`Motion`](crate::widgets::Motion), override this instead.
    fn clip_bounds(&self, bounds: Bounds) -> Option<Bounds> {
        self.clips_children().then_some(bounds)
    }

    /// How many of the widget's first children are inert: covered by a modal layer above them,
    /// so the pointer cannot reach them and Tab skips them. Zero, the default, leaves every child
    /// live. [`Layers`](crate::widgets::Layers) uses it to trap focus in dialogs.
    fn inert_children(&self) -> usize {
        0
    }

    /// Whether this widget is actively coasting a kinetic scroll fling, so a touch down stops
    /// the fling instead of activating a child.
    fn is_flinging(&self, state: StateView<'_>) -> bool {
        let _ = state;
        false
    }

    /// Whether an overlay owned by this widget (such as a scrollbar) should intercept pointer
    /// hit-testing at `(x, y)` before its children.
    fn captures_pointer_at(&self, bounds: Bounds, x: f32, y: f32, state: StateView<'_>) -> bool {
        let _ = (bounds, x, y, state);
        false
    }

    /// Where the widget takes the pointer, given `bounds`, where layout put it. Widgets that
    /// draw somewhere else, such as a [`Motion`](crate::widgets::Motion) moving its content,
    /// return where they show; the area must lie within the widget's children or `bounds`.
    fn hit_bounds(&self, bounds: Bounds) -> Bounds {
        bounds
    }

    /// Next scheduled repaint instant for low-frequency timers such as text cursor blinking.
    fn next_wake(&self, state: StateView<'_>, now: Instant, blink: CursorBlink) -> Option<Instant> {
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

/// [`Widget`] with the message type erased, which is how the tree holds every widget.
pub(crate) trait AnyWidget {
    fn child_count(&self) -> usize;
    fn child(&self, index: usize) -> Option<&Node>;
    fn child_mut(&mut self, index: usize) -> Option<&mut Node>;
    fn mount(&mut self, state: StateView<'_>);
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size;
    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds);
    fn paint(&self, cx: &mut PaintCx<'_>);
    fn event(&mut self, cx: &mut EventCx<'_, Erased>, event: &Event) -> Status;
    fn capture(&mut self, cx: &mut EventCx<'_, Erased>, event: &Event) -> Status;
    fn bubble(&mut self, cx: &mut EventCx<'_, Erased>, event: &Event) -> Status;
    fn flex(&self, axis: Axis) -> f32;
    fn shrink(&self, axis: Axis) -> f32;
    fn main_axis_only(&self) -> bool;
    fn interactive(&self) -> bool;
    fn focusable(&self) -> bool;
    fn tab_stop(&self) -> bool;
    fn retains_focus(&self) -> bool;
    fn accepts_text(&self) -> bool;
    fn accepts_multiline_text(&self) -> bool;
    fn clip_bounds(&self, bounds: Bounds) -> Option<Bounds>;
    fn inert_children(&self) -> usize;
    fn is_flinging(&self, state: StateView<'_>) -> bool;
    fn captures_pointer_at(&self, bounds: Bounds, x: f32, y: f32, state: StateView<'_>) -> bool;
    fn hit_bounds(&self, bounds: Bounds) -> Bounds;
    fn next_wake(&self, state: StateView<'_>, now: Instant, blink: CursorBlink) -> Option<Instant>;
    fn cursor(&self) -> Cursor;
    fn kind(&self) -> &'static str;
}

/// A [`Widget<M>`] seen as an [`AnyWidget`].
struct Typed<W, M> {
    widget: W,
    message: PhantomData<fn() -> M>,
}

impl<W: Widget<M>, M: 'static> AnyWidget for Typed<W, M> {
    fn child_count(&self) -> usize {
        self.widget.children().len()
    }

    fn child(&self, index: usize) -> Option<&Node> {
        self.widget.children().get(index).map(|child| &child.node)
    }

    fn child_mut(&mut self, index: usize) -> Option<&mut Node> {
        self.widget
            .children_mut()
            .get_mut(index)
            .map(|child| &mut child.node)
    }

    fn mount(&mut self, state: StateView<'_>) {
        self.widget.mount(state);
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        self.widget.measure(cx, available)
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.widget.arrange(cx, bounds);
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        self.widget.paint(cx);
    }

    fn event(&mut self, cx: &mut EventCx<'_, Erased>, event: &Event) -> Status {
        self.widget.event(&mut cx.retype(), event)
    }

    fn capture(&mut self, cx: &mut EventCx<'_, Erased>, event: &Event) -> Status {
        self.widget.capture(&mut cx.retype(), event)
    }

    fn bubble(&mut self, cx: &mut EventCx<'_, Erased>, event: &Event) -> Status {
        self.widget.bubble(&mut cx.retype(), event)
    }

    fn flex(&self, axis: Axis) -> f32 {
        self.widget.flex(axis)
    }

    fn shrink(&self, axis: Axis) -> f32 {
        self.widget.shrink(axis)
    }

    fn main_axis_only(&self) -> bool {
        self.widget.main_axis_only()
    }

    fn interactive(&self) -> bool {
        self.widget.interactive()
    }

    fn focusable(&self) -> bool {
        self.widget.focusable()
    }

    fn tab_stop(&self) -> bool {
        self.widget.tab_stop()
    }

    fn retains_focus(&self) -> bool {
        self.widget.retains_focus()
    }

    fn accepts_text(&self) -> bool {
        self.widget.accepts_text()
    }

    fn accepts_multiline_text(&self) -> bool {
        self.widget.accepts_multiline_text()
    }

    fn clip_bounds(&self, bounds: Bounds) -> Option<Bounds> {
        self.widget.clip_bounds(bounds)
    }

    fn inert_children(&self) -> usize {
        self.widget.inert_children()
    }

    fn is_flinging(&self, state: StateView<'_>) -> bool {
        self.widget.is_flinging(state)
    }

    fn captures_pointer_at(&self, bounds: Bounds, x: f32, y: f32, state: StateView<'_>) -> bool {
        self.widget.captures_pointer_at(bounds, x, y, state)
    }

    fn hit_bounds(&self, bounds: Bounds) -> Bounds {
        self.widget.hit_bounds(bounds)
    }

    fn next_wake(&self, state: StateView<'_>, now: Instant, blink: CursorBlink) -> Option<Instant> {
        self.widget.next_wake(state, now, blink)
    }

    fn cursor(&self) -> Cursor {
        self.widget.cursor()
    }

    fn kind(&self) -> &'static str {
        self.widget.kind()
    }
}

/// How many proposals an element remembers the measured size for during one layout.
///
/// Containers measure a child more than once (unbounded, then constrained, then again while
/// arranging); four entries cover the proposals a stack, a scroll view and a wrapping parent make
/// in turn, so nested containers do not re-measure their subtrees for every ancestor.
const MEASURE_SLOTS: usize = 4;

/// The sizes an element measured during the current layout, most recent first.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MeasureCache {
    entries: [Option<(Size, Size)>; MEASURE_SLOTS],
}

impl MeasureCache {
    fn get(&self, proposal: Size) -> Option<Size> {
        self.entries
            .iter()
            .flatten()
            .find(|(cached, _)| same_proposal(*cached, proposal))
            .map(|&(_, size)| size)
    }

    fn insert(&mut self, proposal: Size, size: Size) {
        self.entries.rotate_right(1);
        self.entries[0] = Some((proposal, size));
    }

    pub(crate) fn clear(&mut self) {
        self.entries = [None; MEASURE_SLOTS];
    }
}

/// The smallest bounds holding both; an empty one adds nothing.
fn union(a: Bounds, b: Bounds) -> Bounds {
    if b.is_empty() {
        return a;
    }
    if a.is_empty() {
        return b;
    }
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Bounds::new(
        x,
        y,
        a.right().max(b.right()) - x,
        a.bottom().max(b.bottom()) - y,
    )
}

/// Whether two proposals are the same, treating equal infinities as equal.
fn same_proposal(a: Size, b: Size) -> bool {
    a.width.to_bits() == b.width.to_bits() && a.height.to_bits() == b.height.to_bits()
}

/// One element of the tree with its message type erased.
pub(crate) struct Node {
    pub(crate) widget: Box<dyn AnyWidget>,
    pub(crate) name: Option<String>,
    pub(crate) key: Option<u64>,
    pub(crate) id: WidgetId,
    pub(crate) bounds: Bounds,
    /// What the element's ancestors last arranged it inside, so arranging it again by itself
    /// gives it the same frame.
    pub(crate) frame: Frame,
    /// Its bounds together with every descendant that is not clipped away, which can stick out
    /// of an element while an animation moves it. Hit testing looks for the pointer here.
    pub(crate) reach: Bounds,
    pub(crate) measured: MeasureCache,
    /// Turns messages from this element and its descendants into its parent's message type.
    pub(crate) mapper: Option<Mapper>,
}

impl Node {
    pub(crate) fn children(&self) -> impl DoubleEndedIterator<Item = &Self> + '_ {
        (0..self.widget.child_count()).filter_map(|index| self.widget.child(index))
    }

    pub(crate) fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        if let Some(size) = self.measured.get(available) {
            return size;
        }
        let saved = cx.enter(self.id);
        let size = self.widget.measure(cx, available);
        cx.leave(saved);
        self.measured.insert(available, size);
        size
    }

    pub(crate) fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.bounds = bounds;
        self.frame = cx.frame;
        let saved = cx.enter(self.id);
        self.widget.arrange(cx, bounds);
        cx.leave(saved);
        self.refresh_reach();
    }

    /// Recomputes [`Node::reach`] from the bounds and the children's reach.
    pub(crate) fn refresh_reach(&mut self) {
        let mut reach = self.bounds;
        let clip = self.widget.clip_bounds(self.bounds);
        if clip == Some(self.bounds) {
            self.reach = reach;
            return;
        }
        for child in self.children() {
            let child_reach = match clip {
                Some(clip) => child.reach.intersect(clip),
                None => child.reach,
            };
            reach = union(reach, child_reach);
        }
        self.reach = reach;
    }

    pub(crate) fn paint(&self, cx: &mut PaintCx<'_>) {
        let saved = cx.enter(self.id, self.bounds);
        self.widget.paint(cx);
        cx.leave(saved);
    }
}

/// A widget placed in the tree.
pub struct Element<M> {
    pub(crate) node: Node,
    message: PhantomData<fn() -> M>,
}

impl<M: 'static> Element<M> {
    /// Wraps a widget.
    pub fn new(widget: impl Widget<M> + 'static) -> Self {
        Self {
            node: Node {
                widget: Box::new(Typed {
                    widget,
                    message: PhantomData,
                }),
                name: None,
                key: None,
                id: WidgetId::default(),
                bounds: Bounds::default(),
                frame: Frame::default(),
                reach: Bounds::default(),
                measured: MeasureCache::default(),
                mapper: None,
            },
            message: PhantomData,
        }
    }

    /// Turns every message this element and its descendants send into `N` with `map`, so a
    /// component with its own message type fits into a parent with another.
    ///
    /// ```
    /// use thornyui_widgets::{Element, widgets::button};
    ///
    /// #[derive(Clone)]
    /// enum Counter { Increment }
    ///
    /// enum Message { Left(Counter), Right(Counter) }
    ///
    /// fn counter() -> Element<Counter> {
    ///     button("+").on_press(Counter::Increment).into()
    /// }
    ///
    /// let left: Element<Message> = counter().map(Message::Left);
    /// let right: Element<Message> = counter().map(Message::Right);
    /// # let _ = (left, right);
    /// ```
    #[expect(
        clippy::missing_panics_doc,
        reason = "elements of one type only hold widgets sending that type, so the downcast holds"
    )]
    pub fn map<N: 'static>(self, map: impl Fn(M) -> N + 'static) -> Element<N> {
        let outer: Mapper = Rc::new(move |message: AnyMessage| -> AnyMessage {
            let message = message
                .downcast::<M>()
                .expect("a mapped subtree sends only its own message type");
            Box::new(map(*message))
        });
        let mut node = self.node;
        node.mapper = Some(match node.mapper.take() {
            None => outer,
            Some(inner) => Rc::new(move |message| outer(inner(message))),
        });
        Element {
            node,
            message: PhantomData,
        }
    }
}

impl<M> Element<M> {
    /// Gives the element an automation name, which tests and assistive technology use to find
    /// it. Names should be unique within a window.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.node.name = Some(name.into());
        self
    }

    /// Identifies the element by `key` instead of its position among its siblings, so its state
    /// follows it when items are inserted or reordered.
    ///
    /// Keys must be unique among siblings. When two siblings share one, the [`Ui`](super::Ui)
    /// logs a warning and tells them apart by position, so neither takes the other's state.
    #[must_use]
    pub fn key(mut self, key: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        self.node.key = Some(hasher.finish());
        self
    }

    /// The element's identity, assigned when the tree is mounted.
    pub const fn id(&self) -> WidgetId {
        self.node.id
    }

    /// Where the last layout placed the element.
    pub const fn bounds(&self) -> Bounds {
        self.node.bounds
    }

    /// The element's bounds together with every unclipped descendant, including animated children
    /// drawn outside their layout slot. Containers culling children against a viewport should test
    /// this instead of [`Element::bounds`].
    pub const fn reach(&self) -> Bounds {
        self.node.reach
    }

    /// The element's automation name, if it has one.
    pub fn automation_name(&self) -> Option<&str> {
        self.node.name.as_deref()
    }

    pub(crate) const fn has_name(&self) -> bool {
        self.node.name.is_some()
    }

    /// The widget's size within `available`, remembered until the next layout.
    pub fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        self.node.measure(cx, available)
    }

    /// Places the element at `bounds`.
    pub fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.node.arrange(cx, bounds);
    }

    /// Paints the element and its children.
    pub fn paint(&self, cx: &mut PaintCx<'_>) {
        self.node.paint(cx);
    }

    /// The widget's flex along `axis`; see [`Widget::flex`].
    pub fn flex(&self, axis: Axis) -> f32 {
        self.node.widget.flex(axis)
    }

    /// The widget's shrink factor along `axis`; see [`Widget::shrink`].
    pub fn shrink(&self, axis: Axis) -> f32 {
        self.node.widget.shrink(axis)
    }

    /// Whether the widget's flex applies only along its parent stack's axis; see
    /// [`Widget::main_axis_only`].
    pub fn main_axis_only(&self) -> bool {
        self.node.widget.main_axis_only()
    }
}

/// Converts any widget into an [`Element`] with a name or key.
pub trait WidgetExt<M: 'static>: Widget<M> + Sized + 'static {
    /// The widget as an element with an automation name; see [`Element::name`].
    fn name(self, name: impl Into<String>) -> Element<M> {
        Element::new(self).name(name)
    }

    /// The widget as an element identified by `key`; see [`Element::key`].
    fn key(self, key: impl Hash) -> Element<M> {
        Element::new(self).key(key)
    }

    /// The widget as an element whose messages become `N`; see [`Element::map`].
    fn map<N: 'static>(self, map: impl Fn(M) -> N + 'static) -> Element<N> {
        Element::new(self).map(map)
    }
}

impl<M: 'static, W: Widget<M> + Sized + 'static> WidgetExt<M> for W {}

/// Turns `messages` sent by the element at the end of `mappers`' path into the root's type,
/// innermost mapper first.
pub(crate) fn map_messages(messages: &mut [AnyMessage], mappers: &[Mapper]) {
    if mappers.is_empty() {
        return;
    }
    for message in messages {
        let mut value: AnyMessage = Box::new(());
        std::mem::swap(&mut value, message);
        for mapper in mappers.iter().rev() {
            value = mapper(value);
        }
        *message = value;
    }
}
