//! Layouts that place children by position rather than in a line: [`ZStack`] and [`Grid`].
use crate::ui::{Axis, Element, LayoutCx, PaintCx, Size, Widget};
use thornyui::Bounds;

/// Children drawn on top of each other in the same bounds, later ones above earlier ones, such
/// as a badge over an icon or text over an image. It is as large as its largest child, and every
/// child fills it.
pub struct ZStack<M> {
    children: Vec<Element<M>>,
}

/// Layers `children` on top of each other; see [`ZStack`].
pub fn zstack<M>(children: impl IntoIterator<Item = Element<M>>) -> ZStack<M> {
    ZStack {
        children: children.into_iter().collect(),
    }
}

impl<M> Widget<M> for ZStack<M> {
    fn children(&self) -> &[Element<M>] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.children
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        self.children
            .iter_mut()
            .map(|child| child.measure(cx, available))
            .fold(Size::ZERO, |size, child| {
                Size::new(size.width.max(child.width), size.height.max(child.height))
            })
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        for child in &mut self.children {
            child.arrange(cx, bounds);
        }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        for child in &self.children {
            child.paint(cx);
        }
    }

    fn flex(&self, axis: Axis) -> f32 {
        self.children
            .iter()
            .map(|child| child.flex(axis))
            .fold(0.0, f32::max)
    }

    fn kind(&self) -> &'static str {
        "zstack"
    }
}

/// Children in rows of a fixed number of equally wide columns, filled row by row in the
/// theme's reading direction. Each row is as tall as its tallest child.
pub struct Grid<M> {
    columns: usize,
    spacing: f32,
    children: Vec<Element<M>>,
    /// The height of each row from the last measure.
    rows: Vec<f32>,
}

/// A grid of `columns` columns, at least one, holding `children`; see [`Grid`].
pub fn grid<M>(columns: usize, children: impl IntoIterator<Item = Element<M>>) -> Grid<M> {
    Grid {
        columns: columns.max(1),
        spacing: 0.0,
        children: children.into_iter().collect(),
        rows: Vec::new(),
    }
}

impl<M> Grid<M> {
    /// Leaves `spacing` logical pixels between rows and between columns.
    #[must_use]
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = if spacing.is_finite() {
            spacing.max(0.0)
        } else {
            0.0
        };
        self
    }

    /// The width of each column inside `width`.
    fn column_width(&self, width: f32) -> f32 {
        let gaps = self.spacing * crate::ui::count(self.columns.saturating_sub(1));
        ((width - gaps) / crate::ui::count(self.columns)).max(0.0)
    }
}

impl<M> Widget<M> for Grid<M> {
    fn children(&self) -> &[Element<M>] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.children
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let column = self.column_width(available.width);
        let mut rows = Vec::new();
        let mut widest = 0.0_f32;
        for row in self.children.chunks_mut(self.columns) {
            let mut height = 0.0_f32;
            for child in row {
                let size = child.measure(cx, Size::new(column, available.height));
                height = height.max(size.height);
                widest = widest.max(size.width);
            }
            rows.push(height);
        }
        let gaps = self.spacing * crate::ui::count(rows.len().saturating_sub(1));
        let height = rows.iter().sum::<f32>() + gaps;
        self.rows = rows;
        let columns = crate::ui::count(self.columns.min(self.children.len().max(1)));
        let natural = widest * columns + self.spacing * (columns - 1.0).max(0.0);
        Size::new(natural.min(available.width), height.min(available.height))
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        if self.rows.len() != self.children.len().div_ceil(self.columns) {
            self.measure(cx, Size::new(bounds.width, bounds.height));
        }
        let column = self.column_width(bounds.width);
        let rtl = cx.theme().direction.is_rtl();
        let mut y = bounds.y;
        let spacing = self.spacing;
        let columns = self.columns;
        for (row, height) in self.children.chunks_mut(columns).zip(self.rows.clone()) {
            for (index, child) in row.iter_mut().enumerate() {
                let offset = crate::ui::count(index) * (column + spacing);
                let x = if rtl {
                    bounds.right() - offset - column
                } else {
                    bounds.x + offset
                };
                child.arrange(cx, Bounds::new(x, y, column, height));
            }
            y += height + spacing;
        }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        for child in &self.children {
            child.paint(cx);
        }
    }

    fn flex(&self, axis: Axis) -> f32 {
        if axis == Axis::Horizontal { 1.0 } else { 0.0 }
    }

    fn kind(&self) -> &'static str {
        "grid"
    }
}
