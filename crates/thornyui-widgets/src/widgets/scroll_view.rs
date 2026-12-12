use crate::ui::StateView;
use crate::{
    event::{Event, PointerButton, PointerKind},
    scroll::{
        ScrollAxes, ScrollPolicy, ScrollState, ScrollTarget, ScrollTick, ScrollbarVisibility,
        wheel_line_height,
    },
    ui::{Axis, Element, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use thornyui::Bounds;

/// Default minimum extent along a scrollable axis when measured under an infinite proposal.
const DEFAULT_MIN_EXTENT: f32 = 120.0;

/// A viewport that scrolls its child with physics-based trackpad, touch, stylus and mouse wheel
/// motion, animated overscroll on trackpads, touchscreens and pen displays, and overlay
/// scrollbars.
///
/// A finger or stylus that touches the content and moves drags it along, and a quick lift lets it
/// coast. A mouse drags only the scrollbar thumb.
///
/// By default (`ScrollPolicy::OverflowOnly`), scrolling is off until the child overflows the
/// viewport's bounds. List-like components such as [`ListView`](super::ListView) and
/// [`Carousel`](super::Carousel) enable scrolling and overscroll bounce by default.
pub struct ScrollView<M> {
    child: [Element<M>; 1],
    axes: ScrollAxes,
    policy: ScrollPolicy,
    scrollbars: ScrollbarVisibility,
    min_extent: f32,
    width: Option<f32>,
    height: Option<f32>,
    content_size: Size,
    viewport_size: Size,
}

/// Wraps `child` in a vertical scrollable viewport that activates only when `child` overflows.
pub fn scroll_view<M>(child: impl Into<Element<M>>) -> ScrollView<M> {
    ScrollView {
        child: [child.into()],
        axes: ScrollAxes::Vertical,
        policy: ScrollPolicy::OverflowOnly,
        scrollbars: ScrollbarVisibility::Auto,
        min_extent: DEFAULT_MIN_EXTENT,
        width: None,
        height: None,
        content_size: Size::ZERO,
        viewport_size: Size::ZERO,
    }
}

impl<M> ScrollView<M> {
    /// Which axes may scroll.
    #[must_use]
    pub const fn axes(mut self, axes: ScrollAxes) -> Self {
        self.axes = axes;
        self
    }

    /// Whether scrolling turns on only on overflow (the default) or stays enabled even when the
    /// child fits.
    #[must_use]
    pub const fn policy(mut self, policy: ScrollPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// When overlay scrollbars are shown.
    #[must_use]
    pub const fn scrollbars(mut self, visibility: ScrollbarVisibility) -> Self {
        self.scrollbars = visibility;
        self
    }

    /// Minimum extent reported along a scrollable axis under an unbounded layout proposal.
    #[must_use]
    pub fn min_extent(mut self, extent: f32) -> Self {
        if extent.is_finite() && extent >= 0.0 {
            self.min_extent = extent;
        }
        self
    }

    /// Fixes the viewport's logical width.
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = (width.is_finite() && width >= 0.0).then_some(width);
        self
    }

    /// Fixes the viewport's logical height.
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = (height.is_finite() && height >= 0.0).then_some(height);
        self
    }

    fn content_proposal(&self, viewport: Size) -> Size {
        Size::new(
            if self.axes.horizontal() {
                f32::INFINITY
            } else {
                viewport.width
            },
            if self.axes.vertical() {
                f32::INFINITY
            } else {
                viewport.height
            },
        )
    }

    fn sync_bounds(&self, state: &mut ScrollState) {
        state.set_bounds(
            self.content_size.width,
            self.content_size.height,
            self.viewport_size.width,
            self.viewport_size.height,
        );
    }
}

impl<M> Widget<M> for ScrollView<M> {
    fn children(&self) -> &[Element<M>] {
        &self.child
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.child
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let cap_w = self
            .width
            .map_or(available.width, |w| w.min(available.width));
        let cap_h = self
            .height
            .map_or(available.height, |h| h.min(available.height));
        let proposal = self.content_proposal(Size::new(cap_w, cap_h));
        let natural = self.child[0].measure(cx, proposal);

        let width = if let Some(w) = self.width {
            w.min(available.width)
        } else if self.axes.horizontal() {
            if available.width.is_finite() {
                available.width
            } else {
                natural.width.min(self.min_extent)
            }
        } else {
            natural.width.min(available.width)
        };

        let height = if let Some(h) = self.height {
            h.min(available.height)
        } else if self.axes.vertical() {
            if available.height.is_finite() {
                available.height
            } else {
                natural.height.min(self.min_extent)
            }
        } else {
            natural.height.min(available.height)
        };

        Size::new(width, height)
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        let viewport = Size::new(bounds.width, bounds.height);
        let proposal = self.content_proposal(viewport);
        let natural = self.child[0].measure(cx, proposal);

        let overflow_x = self.axes.horizontal() && natural.width > viewport.width + 0.5;
        let overflow_y = self.axes.vertical() && natural.height > viewport.height + 0.5;

        let child_w = if overflow_x {
            natural.width
        } else {
            viewport.width
        };
        let child_h = if overflow_y {
            natural.height
        } else {
            viewport.height
        };
        if !overflow_x && !overflow_y {
            // Re-measure at the exact finite viewport so flexible children (like spacers) expand.
            self.child[0].measure(cx, viewport);
        }

        self.content_size = Size::new(child_w, child_h);
        self.viewport_size = viewport;

        let (sx, sy) = arranged_offset(cx, self.content_size, viewport);
        let allow_x = self.axes.horizontal() && (self.policy == ScrollPolicy::Always || overflow_x);
        let allow_y = self.axes.vertical() && (self.policy == ScrollPolicy::Always || overflow_y);
        let max_x = (child_w - viewport.width).max(0.0);
        let max_y = (child_h - viewport.height).max(0.0);
        let ox = if allow_x { sx } else { sx.clamp(0.0, max_x) };
        let oy = if allow_y { sy } else { sy.clamp(0.0, max_y) };

        cx.arrange_scrolled(
            &mut self.child[0],
            Bounds::new(bounds.x - ox, bounds.y - oy, child_w, child_h),
            bounds,
            (ox, oy),
        );
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let viewport = cx.bounds();
        cx.scene().push_clip(viewport);
        if !self.child[0].reach().intersect(viewport).is_empty() {
            self.child[0].paint(cx);
        }
        cx.scene().pop_clip();

        let mut bar_state = cx.state::<ScrollState>().cloned().unwrap_or_default();
        self.sync_bounds(&mut bar_state);
        if !cx.is_hovered() && bar_state.bar_drag.is_none() {
            bar_state.bar_hovered = None;
        }
        let theme = cx.theme();
        bar_state.paint_scrollbars(cx.scene(), viewport, theme, self.axes, self.scrollbars);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        handle_scroll_widget_event(
            cx,
            event,
            self.axes,
            self.policy,
            self.scrollbars,
            self.content_size,
            self.viewport_size,
            None,
            None,
        )
    }

    fn flex(&self, axis: Axis) -> f32 {
        match axis {
            Axis::Horizontal => {
                if self.width.is_some() {
                    0.0
                } else if self.axes.horizontal() {
                    1.0
                } else {
                    self.child[0].flex(axis)
                }
            }
            Axis::Vertical => {
                if self.height.is_some() {
                    0.0
                } else if self.axes.vertical() {
                    1.0
                } else {
                    self.child[0].flex(axis)
                }
            }
        }
    }

    fn retains_focus(&self) -> bool {
        true
    }

    fn clips_children(&self) -> bool {
        true
    }

    fn is_flinging(&self, state: StateView<'_>) -> bool {
        state
            .get::<ScrollState>()
            .is_some_and(ScrollState::is_flinging)
    }

    fn captures_pointer_at(&self, bounds: Bounds, x: f32, y: f32, state: StateView<'_>) -> bool {
        scrollbar_captures_pointer(
            bounds,
            x,
            y,
            state,
            self.axes,
            self.scrollbars,
            self.content_size,
            self.viewport_size,
        )
    }
}

/// The scroll offset a container lays its content out at, snapped to physical pixels. It first
/// gives the stored [`ScrollState`] this layout's extents, which pulls a resting offset back
/// inside content that a resize shrank or a viewport that a resize grew. Without stored state
/// the content is unscrolled.
pub(crate) fn arranged_offset(cx: &mut LayoutCx<'_>, content: Size, viewport: Size) -> (f32, f32) {
    if cx.state::<ScrollState>().is_none() {
        return (0.0, 0.0);
    }
    let scale = cx.scale();
    let state = cx.state_mut::<ScrollState>();
    state.set_bounds(
        content.width,
        content.height,
        viewport.width,
        viewport.height,
    );
    state.snapped_offset(scale)
}

/// Shared hit-testing helper for overlay scrollbars.
#[expect(
    clippy::too_many_arguments,
    reason = "shared scrollbar overlay hit-test across ScrollView, ListView and Carousel"
)]
pub(crate) fn scrollbar_captures_pointer(
    bounds: Bounds,
    x: f32,
    y: f32,
    state: StateView<'_>,
    axes: ScrollAxes,
    visibility: ScrollbarVisibility,
    content_size: Size,
    viewport_size: Size,
) -> bool {
    if visibility == ScrollbarVisibility::Never {
        return false;
    }
    let mut bar_state = state.get::<ScrollState>().cloned().unwrap_or_default();
    bar_state.set_bounds(
        content_size.width,
        content_size.height,
        viewport_size.width,
        viewport_size.height,
    );
    let show_v = axes.vertical() && bar_state.y.overflows();
    let show_h = axes.horizontal() && bar_state.x.overflows();
    let both = show_v && show_h;
    (show_v
        && bar_state
            .scrollbar_geometry(bounds, Axis::Vertical, both)
            .is_some_and(|geometry| geometry.hit.contains(x, y)))
        || (show_h
            && bar_state
                .scrollbar_geometry(bounds, Axis::Horizontal, both)
                .is_some_and(|geometry| geometry.hit.contains(x, y)))
}

/// Shared event dispatcher for scroll containers (`ScrollView`, `ListView`, `Carousel`).
#[expect(
    clippy::too_many_arguments,
    reason = "shared event handling across ScrollView, ListView and Carousel"
)]
pub(crate) fn handle_scroll_widget_event<M>(
    cx: &mut EventCx<'_, M>,
    event: &Event,
    axes: ScrollAxes,
    policy: ScrollPolicy,
    scrollbars: ScrollbarVisibility,
    content_size: Size,
    viewport_size: Size,
    snap_x: Option<&dyn Fn(f32) -> f32>,
    snap_y: Option<&dyn Fn(f32) -> f32>,
) -> Status {
    let now = cx.now();
    let scale = cx.scale();
    let reduce_motion = cx.reduce_motion();
    let line_height = wheel_line_height(cx.theme());
    let sync = |state: &mut ScrollState| {
        state.set_bounds(
            content_size.width,
            content_size.height,
            viewport_size.width,
            viewport_size.height,
        );
    };

    match *event {
        Event::Scroll(scroll) => {
            let state = cx.state_mut::<ScrollState>();
            sync(state);
            let handled = state.handle_scroll(
                &scroll,
                axes,
                policy,
                line_height,
                now,
                reduce_motion,
                snap_x,
                snap_y,
            );
            let anim = state.is_animating(scrollbars);
            finish_scroll(cx, handled, anim)
        }
        Event::DragScrollStart { dx, dy, .. } => {
            let state = cx.state_mut::<ScrollState>();
            sync(state);
            let handled = state.handle_drag_start(dx, dy, axes, policy, now);
            let anim = state.is_animating(scrollbars);
            finish_scroll(cx, handled, anim)
        }
        Event::DragScrollMove { dx, dy, .. } => {
            let state = cx.state_mut::<ScrollState>();
            sync(state);
            state.handle_drag_move(dx, dy, axes, policy, now);
            cx.request_arrange();
            Status::Handled
        }
        Event::DragScrollEnd { .. } | Event::DragScrollCancel => {
            let state = cx.state_mut::<ScrollState>();
            sync(state);
            state.handle_drag_end(axes, policy, now, reduce_motion, snap_x, snap_y);
            let anim = state.is_animating(scrollbars);
            finish_scroll(cx, true, anim)
        }
        Event::AnimationFrame { now: frame_now } => {
            let state = cx.state_mut::<ScrollState>();
            sync(state);
            let tick = state.tick(frame_now, scale, scrollbars);
            if tick.moved {
                cx.request_arrange();
            } else {
                cx.request_paint();
            }
            request_frames(cx, tick);
            Status::Handled
        }
        Event::ScrollTo(ref request) => {
            let viewport = cx.bounds();
            let state = cx.state_mut::<ScrollState>();
            sync(state);
            let offsets = match request.target {
                ScrollTarget::Offset { x, y } => (
                    x.filter(|_| axes.horizontal()),
                    y.filter(|_| axes.vertical()),
                ),
                ScrollTarget::Show { bounds, align } => {
                    state.offsets_showing(viewport, bounds, align, axes, scale)
                }
            };
            let moved = state.scroll_to(offsets, &request.transition, now, reduce_motion);
            let anim = state.is_animating(scrollbars);
            finish_scroll(cx, moved, anim)
        }
        Event::Reveal(target) => {
            let viewport = cx.bounds();
            let state = cx.state_mut::<ScrollState>();
            sync(state);
            let moved = state.reveal(viewport, target, axes, scale);
            if moved {
                state.poke_scrollbar(now);
            }
            let anim = state.is_animating(scrollbars);
            finish_scroll(cx, moved, anim)
        }
        Event::PointerPressed { .. }
        | Event::PointerMoved { .. }
        | Event::PointerReleased { .. }
        | Event::PointerCancelled
        | Event::PointerLeft => {
            handle_scrollbar_pointer_event(cx, event, axes, scrollbars, content_size, viewport_size)
        }
        _ => Status::Ignored,
    }
}

fn handle_scrollbar_pointer_event<M>(
    cx: &mut EventCx<'_, M>,
    event: &Event,
    axes: ScrollAxes,
    scrollbars: ScrollbarVisibility,
    content_size: Size,
    viewport_size: Size,
) -> Status {
    let now = cx.now();
    let bounds = cx.bounds();
    let reduce_motion = cx.reduce_motion();
    let sync = |state: &mut ScrollState| {
        state.set_bounds(
            content_size.width,
            content_size.height,
            viewport_size.width,
            viewport_size.height,
        );
    };
    match *event {
        Event::PointerPressed {
            x,
            y,
            button: PointerButton::Left,
            ..
        } => {
            let state = cx.state_mut::<ScrollState>();
            sync(state);
            let handled =
                state.scrollbar_press(bounds, axes, scrollbars, (x, y), now, reduce_motion);
            let anim = state.is_animating(scrollbars);
            capture_scrollbar_drag(cx, handled);
            finish_scroll(cx, handled, anim)
        }
        Event::PointerMoved { x, y } => {
            let state = cx.state_mut::<ScrollState>();
            sync(state);
            let (consumed, changed) = state.scrollbar_move(bounds, axes, scrollbars, x, y, now);
            let anim = state.is_animating(scrollbars);
            if consumed {
                cx.request_arrange();
            } else if changed {
                cx.request_paint();
            }
            if anim {
                cx.request_animation_frame();
            }
            if consumed {
                Status::Handled
            } else {
                Status::Ignored
            }
        }
        Event::PointerReleased {
            button: PointerButton::Left,
            ..
        }
        | Event::PointerCancelled
        | Event::PointerLeft => {
            let state = cx.state_mut::<ScrollState>();
            let released = !matches!(event, Event::PointerLeft) && state.scrollbar_release();
            let unhovered =
                !matches!(event, Event::PointerReleased { .. }) && state.clear_scrollbar_hover();
            if !released && !unhovered {
                return Status::Ignored;
            }
            // The scrollbar is let go of, so it pauses and fades.
            let anim = state.is_animating(scrollbars);
            cx.request_paint();
            if anim {
                cx.request_animation_frame();
            }
            if released {
                Status::Handled
            } else {
                Status::Ignored
            }
        }
        _ => Status::Ignored,
    }
}

/// Keeps a stylus press on a scrollbar dragging the thumb instead of the content. A finger on
/// the thin overlay track is more likely the start of a swipe near the edge, so touch keeps
/// scrolling the content.
pub(crate) fn capture_scrollbar_drag<M>(cx: &mut EventCx<'_, M>, on_scrollbar: bool) {
    if on_scrollbar && cx.pointer_kind() == PointerKind::Stylus {
        cx.capture_drag();
    }
}

/// Asks for the animation frames a scroll container's `tick` needs: the next one while its
/// content moves or its scrollbar fades, else one when its scrollbar starts to fade.
pub(crate) fn request_frames<M>(cx: &mut EventCx<'_, M>, tick: ScrollTick) {
    if tick.animating {
        cx.request_animation_frame();
    } else if let Some(at) = tick.wake_at {
        cx.request_animation_frame_at(at);
    }
}

fn finish_scroll<M>(cx: &mut EventCx<'_, M>, handled: bool, animating: bool) -> Status {
    if !handled {
        return Status::Ignored;
    }
    cx.request_arrange();
    if animating {
        cx.request_animation_frame();
    }
    Status::Handled
}
