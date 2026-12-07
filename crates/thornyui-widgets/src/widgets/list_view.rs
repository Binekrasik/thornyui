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

const DEFAULT_MIN_HEIGHT: f32 = 120.0;

/// A vertical scrollable list of items.
///
/// Scrolling is enabled by default (`ScrollPolicy::Always`), so trackpad, touch and stylus
/// gestures have smooth kinetic coasting and animated overscroll bounce even on short lists,
/// while mouse wheel scrolling glides smoothly whenever the list overflows. Items outside the viewport are skipped
/// when painting.
pub struct ListView<M> {
    items: Vec<Element<M>>,
    spacing: f32,
    padding: f32,
    align: Align,
    scrollbars: ScrollbarVisibility,
    min_height: f32,
    width: Option<f32>,
    height: Option<f32>,
    content_size: Size,
    viewport_size: Size,
}

/// A vertical scrollable list of `items`, 8 logical pixels apart, with scrolling on by default.
pub fn list_view<M>(items: impl IntoIterator<Item = Element<M>>) -> ListView<M> {
    ListView {
        items: items.into_iter().collect(),
        spacing: coordinate(GAP),
        padding: 0.0,
        align: Align::Stretch,
        scrollbars: ScrollbarVisibility::Auto,
        min_height: DEFAULT_MIN_HEIGHT,
        width: None,
        height: None,
        content_size: Size::ZERO,
        viewport_size: Size::ZERO,
    }
}

impl<M> ListView<M> {
    /// Space between neighboring items.
    #[must_use]
    pub const fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }

    /// Empty space inside every edge of the list content.
    #[must_use]
    pub const fn padding(mut self, padding: f32) -> Self {
        self.padding = padding;
        self
    }

    /// Horizontal alignment of items inside the list. Defaults to [`Align::Stretch`].
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// When the overlay scrollbar is shown.
    #[must_use]
    pub const fn scrollbars(mut self, visibility: ScrollbarVisibility) -> Self {
        self.scrollbars = visibility;
        self
    }

    /// Minimum height reported under an unbounded vertical layout proposal.
    #[must_use]
    pub fn min_height(mut self, height: f32) -> Self {
        if height.is_finite() && height >= 0.0 {
            self.min_height = height;
        }
        self
    }

    /// Fixes the list's viewport width.
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = (width.is_finite() && width >= 0.0).then_some(width);
        self
    }

    /// Fixes the list's viewport height.
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = (height.is_finite() && height >= 0.0).then_some(height);
        self
    }

    /// Appends an item to the end of the list.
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

impl<M> Widget<M> for ListView<M> {
    fn children(&self) -> &[Element<M>] {
        &self.items
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.items
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let proposed_w = self
            .width
            .map_or(available.width, |w| w.min(available.width));
        let inner_w = (proposed_w - 2.0 * self.padding).max(0.0);
        let proposal = Size::new(inner_w, f32::INFINITY);
        let mut total_h = self.gaps() + 2.0 * self.padding;
        let mut max_w = 0.0_f32;
        for item in &mut self.items {
            let size = item.measure(cx, proposal);
            total_h += size.height;
            max_w = max_w.max(size.width);
        }
        let width = if let Some(w) = self.width {
            w.min(available.width)
        } else if available.width.is_finite() && self.align == Align::Stretch {
            available.width
        } else {
            (max_w + 2.0 * self.padding).min(available.width)
        };
        let height = if let Some(h) = self.height {
            h.min(available.height)
        } else if available.height.is_finite() {
            available.height
        } else {
            total_h.min(self.min_height)
        };
        Size::new(width, height)
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        let inner_w = (bounds.width - 2.0 * self.padding).max(0.0);
        let proposal = Size::new(inner_w, f32::INFINITY);

        let mut total_h = self.gaps() + 2.0 * self.padding;
        for item in &mut self.items {
            total_h += item.measure(cx, proposal).height;
        }
        self.content_size = Size::new(bounds.width, total_h);
        self.viewport_size = Size::new(bounds.width, bounds.height);

        let oy = cx
            .state::<ScrollState>()
            .map_or(0.0, |state| state.snapped_offset(cx.scale()).1);

        let mut y = bounds.y + self.padding - oy;
        let x_start = bounds.x + self.padding;
        for item in &mut self.items {
            let measured = item.measure(cx, proposal);
            let stretches = self.align == Align::Stretch
                || (item.flex(Axis::Horizontal) > 0.0 && !item.main_axis_only());
            let (w, offset_x) = if stretches {
                (inner_w, 0.0)
            } else {
                let w = measured.width.min(inner_w);
                let ox = match self.align {
                    Align::Start | Align::Stretch => 0.0,
                    Align::Center => (inner_w - w) / 2.0,
                    Align::End => inner_w - w,
                };
                (w, ox)
            };
            cx.arrange_scrolled(
                item,
                Bounds::new(x_start + offset_x, y, w, measured.height),
                bounds,
                (0.0, oy),
            );
            y += measured.height + self.spacing;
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
            ScrollAxes::Vertical,
            self.scrollbars,
        );
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        handle_scroll_widget_event(
            cx,
            event,
            ScrollAxes::Vertical,
            ScrollPolicy::Always,
            self.scrollbars,
            self.content_size,
            self.viewport_size,
            None,
            None,
        )
    }

    fn flex(&self, axis: Axis) -> f32 {
        match axis {
            Axis::Horizontal => 1.0,
            Axis::Vertical => {
                if self.height.is_some() {
                    0.0
                } else {
                    1.0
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
            ScrollAxes::Vertical,
            self.scrollbars,
            self.content_size,
            self.viewport_size,
        )
    }
}
