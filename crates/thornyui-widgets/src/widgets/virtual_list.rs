//! A scrolling list that builds only the rows it shows.
use super::scroll_view::{handle_scroll_widget_event, scrollbar_captures_pointer};
use crate::{
    event::Event,
    scroll::{ScrollAxes, ScrollPolicy, ScrollState, ScrollbarVisibility},
    ui::{
        Axis, Element, EventCx, LayoutCx, PaintCx, Size, StateView, Status, Widget, state::States,
        tree,
    },
};
use std::{ops::Range, rc::Rc};
use thornyui::Bounds;

/// Rows built beyond each edge of the viewport, so a short scroll shows rows that are already
/// laid out.
const OVERSCAN: usize = 4;

/// The most rows built at once, whatever the viewport's height, so a tiny row height cannot make
/// a frame build millions of elements.
const MAX_BUILT: usize = 4096;

/// Builds the row at an index.
type Build<M> = Rc<dyn Fn(usize) -> Element<M>>;

/// A vertical list of `count` rows of one height that builds, measures, arranges and paints only
/// the rows in view.
///
/// Its cost per frame follows the viewport, not the item count, so it suits logs, file lists and
/// tables with millions of rows. Each row's identity comes from its index, or from the key the
/// builder gives it, so the state of a row (a caret, a hover) follows it while it stays built.
/// Scrolling, kinetic coasting, overscroll and the scrollbar behave as in
/// [`list_view`](super::list_view).
pub struct VirtualList<M> {
    count: usize,
    row_height: f32,
    spacing: f32,
    build: Build<M>,
    rows: Vec<Element<M>>,
    /// The indices of `rows`.
    built: Range<usize>,
    scrollbars: ScrollbarVisibility,
    height: Option<f32>,
    min_height: f32,
    content_size: Size,
    viewport_size: Size,
}

/// A virtual list of `count` rows, each `row_height` logical pixels tall, built by `build` as
/// they scroll into view.
///
/// ```
/// use thornyui_widgets::{Element, WidgetExt, widgets::{text, virtual_list}};
///
/// let lines: Element<()> = virtual_list(1_000_000, 20.0, |index| {
///     text(format!("Line {index}")).into()
/// })
/// .name("log");
/// # let _ = lines;
/// ```
pub fn virtual_list<M>(
    count: usize,
    row_height: f32,
    build: impl Fn(usize) -> Element<M> + 'static,
) -> VirtualList<M> {
    VirtualList {
        count,
        row_height: if row_height.is_finite() && row_height > 0.0 {
            row_height
        } else {
            1.0
        },
        spacing: 0.0,
        build: Rc::new(build),
        rows: Vec::new(),
        built: 0..0,
        scrollbars: ScrollbarVisibility::Auto,
        height: None,
        min_height: 120.0,
        content_size: Size::ZERO,
        viewport_size: Size::ZERO,
    }
}

impl<M> VirtualList<M> {
    /// Space between neighboring rows.
    #[must_use]
    pub fn spacing(mut self, spacing: f32) -> Self {
        if spacing.is_finite() && spacing >= 0.0 {
            self.spacing = spacing;
        }
        self
    }

    /// When the overlay scrollbar shows.
    #[must_use]
    pub const fn scrollbars(mut self, visibility: ScrollbarVisibility) -> Self {
        self.scrollbars = visibility;
        self
    }

    /// Fixes the viewport's height.
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = (height.is_finite() && height >= 0.0).then_some(height);
        self
    }

    /// The height reported when the parent leaves the height unbounded.
    #[must_use]
    pub fn min_height(mut self, height: f32) -> Self {
        if height.is_finite() && height >= 0.0 {
            self.min_height = height;
        }
        self
    }

    /// The distance from one row's top to the next one's.
    fn pitch(&self) -> f32 {
        self.row_height + self.spacing
    }

    fn content_height(&self) -> f32 {
        let count = f64::from(u32::try_from(self.count).unwrap_or(u32::MAX));
        #[expect(
            clippy::cast_possible_truncation,
            reason = "f32 is precise enough for a scroll extent"
        )]
        let height = (count * f64::from(self.pitch()) - f64::from(self.spacing)).max(0.0) as f32;
        height
    }

    /// The rows to build for a viewport `height` tall scrolled to `offset`.
    fn visible(&self, offset: f32, height: f32) -> Range<usize> {
        let pitch = self.pitch();
        let row = |y: f32| -> usize {
            let index = (y / pitch).floor();
            if index.is_finite() && index > 0.0 {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "positive and finite, and clamped to the count below"
                )]
                let index = index.min(9.0e15) as usize;
                index
            } else {
                0
            }
        };
        let first = row(offset).saturating_sub(OVERSCAN).min(self.count);
        let last = row(offset + height)
            .saturating_add(1 + OVERSCAN)
            .min(self.count)
            .min(first.saturating_add(MAX_BUILT));
        first..last.max(first)
    }

    /// The row at `index`, keyed by its index unless the builder gave it a key.
    fn row(&self, index: usize) -> Element<M> {
        let row = (self.build)(index);
        if row.node.key.is_some() {
            row
        } else {
            row.key(index)
        }
    }

    /// Builds the rows in `wanted`, keeping the ones already built, and gives new rows their
    /// identity under the list's `parent` identity.
    fn build_rows(&mut self, wanted: Range<usize>, parent: u64, states: &States) {
        if wanted == self.built {
            return;
        }
        let mut old: Vec<Option<Element<M>>> = std::mem::take(&mut self.rows)
            .into_iter()
            .map(Some)
            .collect();
        let previous = self.built.clone();
        let mut mounted = tree::Mounted::default();
        self.rows = wanted
            .clone()
            .map(|index| {
                if previous.contains(&index)
                    && let Some(row) = old[index - previous.start].take()
                {
                    return row;
                }
                let mut row = self.row(index);
                tree::mount(&mut row.node, parent, index, false, states, &mut mounted);
                row
            })
            .collect();
        self.built = wanted;
    }
}

impl<M> Widget<M> for VirtualList<M> {
    fn children(&self) -> &[Element<M>] {
        &self.rows
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.rows
    }

    fn mount(&mut self, state: StateView<'_>) {
        // Build the rows the list showed before the rebuild, so their state survives it; the Ui
        // gives them their identities next.
        let (offset, viewport) = state
            .get::<ScrollState>()
            .map_or((0.0, 0.0), |scroll| (scroll.y.offset, scroll.y.viewport));
        let wanted = self.visible(offset, viewport.max(self.min_height));
        self.rows = wanted.clone().map(|index| self.row(index)).collect();
        self.built = wanted;
    }

    fn measure(&mut self, _cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let height = if let Some(height) = self.height {
            height.min(available.height)
        } else if available.height.is_finite() {
            available.height
        } else {
            self.content_height().min(self.min_height)
        };
        let width = if available.width.is_finite() {
            available.width
        } else {
            0.0
        };
        Size::new(width, height)
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.content_size = Size::new(bounds.width, self.content_height());
        self.viewport_size = Size::new(bounds.width, bounds.height);
        let offset = cx
            .state::<ScrollState>()
            .map_or(0.0, |state| state.snapped_offset(cx.scale()).1);
        let wanted = self.visible(offset, bounds.height);
        self.build_rows(wanted, cx.id().raw(), cx.states);
        let proposal = Size::new(bounds.width, self.row_height);
        let pitch = self.pitch();
        let first = self.built.start;
        for (step, row) in self.rows.iter_mut().enumerate() {
            let index = f64::from(u32::try_from(first + step).unwrap_or(u32::MAX));
            #[expect(
                clippy::cast_possible_truncation,
                reason = "row positions are far inside f32's range of exact enough values"
            )]
            let top = (index * f64::from(pitch)) as f32;
            row.measure(cx, proposal);
            cx.arrange_scrolled(
                row,
                Bounds::new(
                    bounds.x,
                    bounds.y + top - offset,
                    bounds.width,
                    self.row_height,
                ),
                bounds,
                (0.0, offset),
            );
        }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let viewport = cx.bounds();
        cx.scene().push_clip(viewport);
        for row in &self.rows {
            if !row.bounds().intersect(viewport).is_empty() {
                row.paint(cx);
            }
        }
        cx.scene().pop_clip();
        let mut bars = cx.state::<ScrollState>().cloned().unwrap_or_default();
        bars.set_bounds(
            self.content_size.width,
            self.content_size.height,
            self.viewport_size.width,
            self.viewport_size.height,
        );
        if !cx.is_hovered() && bars.bar_drag.is_none() {
            bars.bar_hovered = None;
        }
        let theme = cx.theme();
        bars.paint_scrollbars(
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
            Axis::Vertical => f32::from(u8::from(self.height.is_none())),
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
