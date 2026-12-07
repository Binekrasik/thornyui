use super::{
    Align,
    scroll_view::{handle_scroll_widget_event, scrollbar_captures_pointer},
};
use crate::ui::StateView;
use crate::{
    event::Event,
    scroll::{ScrollAxes, ScrollPolicy, ScrollState, ScrollbarVisibility},
    ui::{Axis, Element, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use thornyui::{Bounds, geometry::coordinate, theme::GAP};

const DEFAULT_MIN_WIDTH: f32 = 160.0;

/// A horizontal scrollable strip of items.
///
/// Scrolling is enabled by default (`ScrollPolicy::Always`), mapping vertical wheel ticks to
/// horizontal motion and providing floaty kinetic coasting and animated overscroll bounce on
/// trackpads, touchscreens and pen displays. Enable [`snap`](Carousel::snap) to spring to the nearest item
/// after a fling or wheel step.
pub struct Carousel<M> {
    items: Vec<Element<M>>,
    spacing: f32,
    padding: f32,
    align: Align,
    snap: bool,
    scrollbars: ScrollbarVisibility,
    min_width: f32,
    width: Option<f32>,
    height: Option<f32>,
    content_size: Size,
    viewport_size: Size,
    snap_stops: Vec<f32>,
}

/// A horizontal scrollable carousel of `items`, 8 logical pixels apart, with scrolling on by
/// default.
pub fn carousel<M>(items: impl IntoIterator<Item = Element<M>>) -> Carousel<M> {
    Carousel {
        items: items.into_iter().collect(),
        spacing: coordinate(GAP),
        padding: 0.0,
        align: Align::Center,
        snap: false,
        scrollbars: ScrollbarVisibility::Auto,
        min_width: DEFAULT_MIN_WIDTH,
        width: None,
        height: None,
        content_size: Size::ZERO,
        viewport_size: Size::ZERO,
        snap_stops: Vec::new(),
    }
}

impl<M> Carousel<M> {
    /// Space between neighboring items.
    #[must_use]
    pub const fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }

    /// Empty space inside every edge of the carousel content.
    #[must_use]
    pub const fn padding(mut self, padding: f32) -> Self {
        self.padding = padding;
        self
    }

    /// Vertical alignment of items inside the carousel. Defaults to [`Align::Center`].
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Whether releasing a gesture or scrolling by wheel springs to the nearest item edge.
    #[must_use]
    pub const fn snap(mut self, snap: bool) -> Self {
        self.snap = snap;
        self
    }

    /// When the horizontal overlay scrollbar is shown.
    #[must_use]
    pub const fn scrollbars(mut self, visibility: ScrollbarVisibility) -> Self {
        self.scrollbars = visibility;
        self
    }

    /// Minimum width reported under an unbounded horizontal layout proposal.
    #[must_use]
    pub fn min_width(mut self, width: f32) -> Self {
        if width.is_finite() && width >= 0.0 {
            self.min_width = width;
        }
        self
    }

    /// Fixes the carousel's logical width.
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = (width.is_finite() && width >= 0.0).then_some(width);
        self
    }

    /// Fixes the carousel's logical height.
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = (height.is_finite() && height >= 0.0).then_some(height);
        self
    }

    /// Appends an item to the end of the carousel.
    #[must_use]
    pub fn push(mut self, item: impl Into<Element<M>>) -> Self {
        self.items.push(item.into());
        self
    }

    fn gaps(&self) -> f32 {
        coordinate(u32::try_from(self.items.len().saturating_sub(1)).unwrap_or(u32::MAX))
            * self.spacing
    }
}

impl<M> Widget<M> for Carousel<M> {
    fn children(&self) -> &[Element<M>] {
        &self.items
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.items
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let cap_h = self
            .height
            .map_or(available.height, |h| h.min(available.height));
        let inner_h = (cap_h - 2.0 * self.padding).max(0.0);
        let proposal = Size::new(f32::INFINITY, inner_h);
        let mut total_w = self.gaps() + 2.0 * self.padding;
        let mut max_h = 0.0_f32;
        for item in &mut self.items {
            let size = item.measure(cx, proposal);
            total_w += size.width;
            max_h = max_h.max(size.height);
        }
        let width = if let Some(w) = self.width {
            w.min(available.width)
        } else if available.width.is_finite() {
            available.width
        } else {
            total_w.min(self.min_width)
        };
        let height = if let Some(h) = self.height {
            h.min(available.height)
        } else {
            (max_h + 2.0 * self.padding).min(available.height)
        };
        Size::new(width, height)
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        let inner_h = (bounds.height - 2.0 * self.padding).max(0.0);
        let proposal = Size::new(f32::INFINITY, inner_h);

        let mut total_w = self.gaps() + 2.0 * self.padding;
        self.snap_stops.clear();
        let mut cursor_x = 0.0_f32;
        for item in &mut self.items {
            self.snap_stops.push(cursor_x);
            let measured = item.measure(cx, proposal);
            total_w += measured.width;
            cursor_x += measured.width + self.spacing;
        }
        self.content_size = Size::new(total_w, bounds.height);
        self.viewport_size = Size::new(bounds.width, bounds.height);

        let ox = cx
            .state::<ScrollState>()
            .map_or(0.0, |state| state.snapped_offset(cx.scale()).0);

        let mut x = bounds.x + self.padding - ox;
        let y_start = bounds.y + self.padding;
        for item in &mut self.items {
            let measured = item.measure(cx, proposal);
            let stretches = self.align == Align::Stretch
                || (item.flex(Axis::Vertical) > 0.0 && !item.main_axis_only());
            let (h, offset_y) = if stretches {
                (inner_h, 0.0)
            } else {
                let h = measured.height.min(inner_h);
                let oy = match self.align {
                    Align::Start | Align::Stretch => 0.0,
                    Align::Center => (inner_h - h) / 2.0,
                    Align::End => inner_h - h,
                };
                (h, oy)
            };
            cx.arrange_scrolled(
                item,
                Bounds::new(x, y_start + offset_y, measured.width, h),
                bounds,
                (ox, 0.0),
            );
            x += measured.width + self.spacing;
        }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let viewport = cx.bounds();
        cx.scene().push_clip(viewport);
        for item in &self.items {
            if !item.bounds().intersect(viewport).is_empty() {
                item.paint(cx);
            }
        }
        cx.scene().pop_clip();

        let mut bar_state = cx.state::<ScrollState>().cloned().unwrap_or_default();
        bar_state.set_bounds(
            self.content_size.width,
            self.content_size.height,
            self.viewport_size.width,
            self.viewport_size.height,
        );
        if !cx.is_hovered() && bar_state.bar_drag.is_none() {
            bar_state.bar_hovered = None;
        }
        let theme = cx.theme();
        bar_state.paint_scrollbars(
            cx.scene(),
            viewport,
            theme,
            ScrollAxes::Horizontal,
            self.scrollbars,
        );
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let stops = &self.snap_stops;
        let snap_fn = |projected: f32| -> f32 {
            stops
                .iter()
                .copied()
                .min_by(|a, b| (a - projected).abs().total_cmp(&(b - projected).abs()))
                .unwrap_or(projected)
        };
        let snap_x: Option<&dyn Fn(f32) -> f32> =
            (self.snap && !stops.is_empty()).then_some(&snap_fn);
        handle_scroll_widget_event(
            cx,
            event,
            ScrollAxes::Horizontal,
            ScrollPolicy::Always,
            self.scrollbars,
            self.content_size,
            self.viewport_size,
            snap_x,
            None,
        )
    }

    fn flex(&self, axis: Axis) -> f32 {
        match axis {
            Axis::Horizontal => {
                if self.width.is_some() {
                    0.0
                } else {
                    1.0
                }
            }
            Axis::Vertical => 0.0,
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
            ScrollAxes::Horizontal,
            self.scrollbars,
            self.content_size,
            self.viewport_size,
        )
    }
}
