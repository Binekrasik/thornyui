//! What widgets may use while laying out, painting and handling events.
use super::{
    ClipboardRequest, WidgetId,
    element::AnyMessage,
    state::{StateView, States},
};
use crate::{
    event::{Modifiers, PointerKind, Stylus},
    text_edit::CursorBlink,
    window::{WindowRequest, WindowState},
};
use std::{
    collections::{HashMap, HashSet},
    marker::PhantomData,
    time::Instant,
};
use thornyui::{Bounds, Glyphs, Scene, TextSystem, Theme, controls::ControlState};

/// What layout code may use.
pub struct LayoutCx<'a> {
    pub(crate) text: &'a mut TextSystem,
    pub(crate) theme: &'a Theme,
    pub(crate) window: &'a WindowState,
    pub(crate) states: &'a States,
    pub(crate) id: WidgetId,
    pub(crate) scale: f32,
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

    /// The element's retained state of type `T`, if it has stored one.
    pub fn state<T: 'static>(&self) -> Option<&'a T> {
        self.states.get(self.id)
    }

    pub(crate) const fn enter(&mut self, id: WidgetId) -> WidgetId {
        let saved = self.id;
        self.id = id;
        saved
    }

    pub(crate) const fn leave(&mut self, saved: WidgetId) {
        self.id = saved;
    }
}

/// Hover, press and focus as painting sees them.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Interaction {
    pub(crate) hover: Option<WidgetId>,
    pub(crate) pressed: Option<WidgetId>,
    pub(crate) press_inside: bool,
    pub(crate) focus: Option<WidgetId>,
    pub(crate) focus_visible: bool,
    pub(crate) window_focused: bool,
}

/// What painting code may use, for the element being painted.
pub struct PaintCx<'a> {
    pub(crate) scene: &'a mut Scene,
    pub(crate) text: &'a mut TextSystem,
    pub(crate) glyphs: &'a mut Glyphs,
    pub(crate) theme: &'a Theme,
    pub(crate) window: &'a WindowState,
    pub(crate) interaction: Interaction,
    pub(crate) states: &'a States,
    pub(crate) id: WidgetId,
    pub(crate) bounds: Bounds,
    pub(crate) now: Instant,
    pub(crate) cursor_blink: CursorBlink,
    pub(crate) repaint_at: Option<Instant>,
}

impl<'a> PaintCx<'a> {
    /// Asks for the window to be painted again at `at`, for something that changes with time
    /// alone, such as a busy indicator. The request lasts for one paint: ask again each time to
    /// keep moving.
    pub fn request_repaint_at(&mut self, at: Instant) {
        self.repaint_at = Some(self.repaint_at.map_or(at, |current| current.min(at)));
    }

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

    /// The element's retained state of type `T`, if it has stored one.
    pub fn state<T: 'static>(&self) -> Option<&'a T> {
        self.states.get(self.id)
    }

    /// The frame timestamp used for timed paint state such as cursor blinking.
    pub const fn now(&self) -> Instant {
        self.now
    }

    /// The active text cursor blink cadence.
    pub const fn cursor_blink(&self) -> CursorBlink {
        self.cursor_blink
    }

    pub(crate) const fn enter(&mut self, id: WidgetId, bounds: Bounds) -> (WidgetId, Bounds) {
        let saved = (self.id, self.bounds);
        (self.id, self.bounds) = (id, bounds);
        saved
    }

    pub(crate) const fn leave(&mut self, saved: (WidgetId, Bounds)) {
        (self.id, self.bounds) = saved;
    }
}

/// A widget's request to change keyboard focus, carried out once its handler returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusRequest {
    /// Focus this widget.
    Take(WidgetId),
    /// Clear focus if this widget has it.
    Release(WidgetId),
}

/// Everything event handlers produce, collected by the [`Ui`](super::Ui) for its host.
#[derive(Default)]
pub(crate) struct Effects {
    pub(crate) messages: Vec<AnyMessage>,
    pub(crate) requests: Vec<WindowRequest>,
    pub(crate) clipboard: Vec<ClipboardRequest>,
    pub(crate) local_clipboard: Option<String>,
    pub(crate) ime_cursors: HashMap<WidgetId, Bounds>,
    pub(crate) arrange: HashSet<WidgetId>,
    pub(crate) animating: HashSet<WidgetId>,
    pub(crate) wakes: HashMap<WidgetId, Instant>,
    pub(crate) focus: Vec<FocusRequest>,
    pub(crate) repaint: bool,
}

/// The facts about one event delivery that do not change while the handler runs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EventInfo {
    pub(crate) id: WidgetId,
    pub(crate) target: WidgetId,
    pub(crate) bounds: Bounds,
    pub(crate) modifiers: Modifiers,
    pub(crate) has_focus: bool,
    pub(crate) pointer_kind: PointerKind,
    pub(crate) stylus: Option<Stylus>,
    pub(crate) now: Instant,
    pub(crate) scale: f32,
    pub(crate) reduce_motion: bool,
}

/// What event handling code may use, for the element receiving the event.
pub struct EventCx<'a, M> {
    pub(crate) fx: &'a mut Effects,
    pub(crate) states: &'a mut States,
    pub(crate) text: &'a mut TextSystem,
    pub(crate) theme: &'a Theme,
    pub(crate) window: &'a WindowState,
    pub(crate) info: EventInfo,
    pub(crate) drag_captured: &'a mut bool,
    pub(crate) message: PhantomData<fn(M)>,
}

impl<M: 'static> EventCx<'_, M> {
    /// Sends `message` to the application, which the host collects with
    /// [`Ui::take_messages`](super::Ui::take_messages).
    pub fn emit(&mut self, message: M) {
        self.fx.messages.push(Box::new(message));
        self.fx.repaint = true;
    }
}

impl<'a, M> EventCx<'a, M> {
    /// The same context for a handler with another message type.
    pub(crate) fn retype<N>(&mut self) -> EventCx<'_, N> {
        EventCx {
            fx: self.fx,
            states: self.states,
            text: self.text,
            theme: self.theme,
            window: self.window,
            info: self.info,
            drag_captured: self.drag_captured,
            message: PhantomData,
        }
    }

    /// Asks for the window to be painted again, after a change only the widget's state shows.
    pub fn request_paint(&mut self) {
        self.fx.repaint = true;
    }

    /// Asks for this widget to be arranged again at its existing bounds without re-measuring
    /// cached descendants, and repainted.
    pub fn request_arrange(&mut self) {
        self.fx.arrange.insert(self.info.id);
        self.fx.repaint = true;
    }

    /// Asks to receive an [`Event::AnimationFrame`](crate::Event::AnimationFrame) on the next
    /// display frame.
    pub fn request_animation_frame(&mut self) {
        self.fx.animating.insert(self.info.id);
    }

    /// Asks to receive an [`Event::AnimationFrame`](crate::Event::AnimationFrame) on the first
    /// display frame at or after `at`, for an animation that shows nothing new until then, such
    /// as a pause before a fade. The window draws nothing and sleeps until then. Any animation
    /// frame the widget receives earlier cancels the request, so the widget asks again for what
    /// it still needs.
    pub fn request_animation_frame_at(&mut self, at: Instant) {
        self.fx
            .wakes
            .entry(self.info.id)
            .and_modify(|wake| *wake = (*wake).min(at))
            .or_insert(at);
    }

    /// Moves keyboard focus to this widget once the handler returns, if it is
    /// [focusable](super::Widget::focusable) and not covered by a modal layer.
    pub fn request_focus(&mut self) {
        self.fx.focus.push(FocusRequest::Take(self.info.id));
    }

    /// Clears keyboard focus once the handler returns, if this widget has it.
    pub fn release_focus(&mut self) {
        self.fx.focus.push(FocusRequest::Release(self.info.id));
    }

    /// Asks the window system to act on the window, for example to start moving it while the
    /// pointer button that pressed this widget is held.
    pub fn window_request(&mut self, request: WindowRequest) {
        self.fx.requests.push(request);
    }

    /// Places `text` on the clipboard.
    pub fn copy(&mut self, text: String) {
        self.fx.local_clipboard = Some(text.clone());
        self.fx.clipboard.push(ClipboardRequest::Copy(text));
    }

    /// Asks the host to read clipboard text and deliver it via
    /// [`Event::Paste`](crate::Event::Paste).
    pub fn request_paste(&mut self) {
        self.fx
            .clipboard
            .push(ClipboardRequest::Paste(self.info.id));
    }

    /// Offers `text` as the primary selection, which a middle click pastes in other
    /// applications. Text fields offer their selection this way.
    pub fn set_primary_selection(&mut self, text: String) {
        self.fx.clipboard.push(ClipboardRequest::SetPrimary(text));
    }

    /// Asks the host to read the primary selection and deliver it via
    /// [`Event::Paste`](crate::Event::Paste), as a middle click does.
    pub fn request_primary_paste(&mut self) {
        self.fx
            .clipboard
            .push(ClipboardRequest::PastePrimary(self.info.id));
    }

    /// Sets the caret rectangle relative to this widget's top-left corner, for input method
    /// candidate window placement.
    pub fn set_ime_cursor(&mut self, local_bounds: Bounds) {
        self.fx.ime_cursors.insert(self.info.id, local_bounds);
    }

    /// Clears any custom input method caret rectangle for this widget.
    pub fn clear_ime_cursor(&mut self) {
        self.fx.ime_cursors.remove(&self.info.id);
    }

    /// The window's state.
    pub const fn window(&self) -> &'a WindowState {
        self.window
    }

    /// Where the element sits.
    pub const fn bounds(&self) -> Bounds {
        self.info.bounds
    }

    /// The element's identity.
    pub const fn id(&self) -> WidgetId {
        self.info.id
    }

    /// The widget the event is meant for. It differs from [`EventCx::id`] while an ancestor
    /// sees the event in [`Widget::capture`](super::Widget::capture) or
    /// [`Widget::bubble`](super::Widget::bubble).
    pub const fn target(&self) -> WidgetId {
        self.info.target
    }

    /// Modifiers held now.
    pub const fn modifiers(&self) -> Modifiers {
        self.info.modifiers
    }

    /// Whether the element has keyboard focus.
    pub const fn has_focus(&self) -> bool {
        self.info.has_focus
    }

    /// Whether the current pointer event came from a mouse, a touchscreen or a stylus.
    pub const fn pointer_kind(&self) -> PointerKind {
        self.info.pointer_kind
    }

    /// The tool, pressure and tilt of the stylus when the current pointer event came from one.
    pub const fn stylus(&self) -> Option<Stylus> {
        self.info.stylus
    }

    /// Keeps the touch or stylus press this widget is handling from becoming a drag-scroll of an
    /// enclosing scroll container. The widget then receives the drag as
    /// [`Event::PointerMoved`](crate::Event::PointerMoved), as it would from a mouse. Call it
    /// while handling [`Event::PointerPressed`](crate::Event::PointerPressed), for example when
    /// the press lands on a scrollbar thumb or a slider.
    pub fn capture_drag(&mut self) {
        *self.drag_captured = true;
    }

    /// The timestamp of this event.
    pub const fn now(&self) -> Instant {
        self.info.now
    }

    /// Physical pixels per logical pixel.
    pub const fn scale(&self) -> f32 {
        self.info.scale
    }

    /// Whether animations should settle immediately.
    pub const fn reduce_motion(&self) -> bool {
        self.info.reduce_motion
    }

    /// Fonts, for measuring text.
    pub fn text(&mut self) -> &mut TextSystem {
        self.text
    }

    /// The window's theme.
    pub const fn theme(&self) -> &'a Theme {
        self.theme
    }

    /// The element's retained state of type `T`, if it has stored one.
    pub fn state<T: 'static>(&self) -> Option<&T> {
        self.states.get(self.info.id)
    }

    /// The element's retained state of type `T`, created with its default on first use.
    ///
    /// Each type has its own slot, so a widget can keep several kinds of state and asking for
    /// one never discards another.
    pub fn state_mut<T: Default + 'static>(&mut self) -> &mut T {
        self.states.get_or_default(self.info.id)
    }

    /// The element's retained state, read-only, as the [`Widget`](super::Widget) methods outside
    /// event handling see it.
    pub fn state_view(&self) -> StateView<'_> {
        StateView::new(self.states, self.info.id)
    }
}
