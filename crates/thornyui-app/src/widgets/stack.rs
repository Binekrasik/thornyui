use crate::ui::{Axis, Element, LayoutCx, PaintCx, Size, Widget};
use thornyui::Bounds;

/// Where children sit across a stack's axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    /// The left or top edge.
    #[default]
    Start,
    /// The middle.
    Center,
    /// The right or bottom edge.
    End,
    /// The full extent.
    Stretch,
}

/// Children laid out one after another along an axis.
///
/// Children keep their measured size along the axis, except flexible ones such as
/// [`spacer`] and [`text_input`](super::text_input), which share the space left over. Across
/// the axis, children follow the stack's [`Align`], and flexible ones stretch.
pub struct Stack<M> {
    axis: Axis,
    children: Vec<Element<M>>,
    spacing: f32,
    padding: f32,
    align: Align,
}

/// Children stacked top to bottom, 8 logical pixels apart.
pub fn vstack<M>(children: impl IntoIterator<Item = Element<M>>) -> Stack<M> {
    Stack::new(Axis::Vertical, children)
}

/// Children placed left to right, 8 logical pixels apart.
pub fn hstack<M>(children: impl IntoIterator<Item = Element<M>>) -> Stack<M> {
    Stack::new(Axis::Horizontal, children)
}

impl<M> Stack<M> {
    /// A stack along `axis`.
    pub fn new(axis: Axis, children: impl IntoIterator<Item = Element<M>>) -> Self {
        Self {
            axis,
            children: children.into_iter().collect(),
            spacing: thornyui::geometry::coordinate(thornyui::theme::GAP),
            padding: 0.0,
            align: Align::Start,
        }
    }

    /// The space between neighboring children.
    #[must_use]
    pub const fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }

    /// Empty space inside every edge.
    #[must_use]
    pub const fn padding(mut self, padding: f32) -> Self {
        self.padding = padding;
        self
    }

    /// Where children sit across the axis.
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Adds a child at the end.
    #[must_use]
    pub fn push(mut self, child: impl Into<Element<M>>) -> Self {
        self.children.push(child.into());
        self
    }

    fn gaps(&self) -> f32 {
        thornyui::geometry::coordinate(
            u32::try_from(self.children.len().saturating_sub(1)).unwrap_or(u32::MAX),
        ) * self.spacing
    }

    fn stretches(&self, child: &Element<M>) -> bool {
        self.align == Align::Stretch
            || (child.flex(self.axis.cross()) > 0.0 && !child.widget().main_axis_only())
    }

    /// The proposal each child is measured with: unlimited along the axis, the inner extent
    /// across it.
    fn child_proposal(&self, inner_cross: f32) -> Size {
        self.axis.size(f32::INFINITY, inner_cross)
    }
}

impl<M> Widget<M> for Stack<M> {
    fn children(&self) -> &[Element<M>] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.children
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let (axis, padding) = (self.axis, self.padding);
        let inner_cross = (axis.cross().of(available) - 2.0 * padding).max(0.0);
        let proposal = self.child_proposal(inner_cross);
        let (mut main, mut cross) = (self.gaps(), 0.0_f32);
        let (mut flexible, mut stretching) = (false, false);
        for index in 0..self.children.len() {
            let size = self.children[index].measure(cx, proposal);
            main += axis.of(size);
            cross = cross.max(axis.cross().of(size));
            flexible |= self.children[index].flex(axis) > 0.0;
            stretching |= self.stretches(&self.children[index]);
        }
        let mut main = main + 2.0 * padding;
        let mut cross = cross + 2.0 * padding;
        let (available_main, available_cross) = (axis.of(available), axis.cross().of(available));
        if flexible && available_main.is_finite() {
            main = available_main;
        }
        if stretching && available_cross.is_finite() {
            cross = available_cross;
        }
        axis.size(main.min(available_main), cross.min(available_cross))
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        let axis = self.axis;
        let inner = bounds.inset(self.padding, self.padding);
        let inner_main = axis.of(Size::new(inner.width, inner.height));
        let inner_cross = axis.cross().of(Size::new(inner.width, inner.height));
        let proposal = self.child_proposal(inner_cross);

        let mut fixed = self.gaps();
        let mut total_flex = 0.0;
        for child in &mut self.children {
            let flex = child.flex(axis);
            if flex > 0.0 {
                total_flex += flex;
            } else {
                fixed += axis.of(child.measure(cx, proposal));
            }
        }
        let leftover = (inner_main - fixed).max(0.0);

        let mut position = axis.start(inner);
        let cross_start = axis.cross().start(inner);
        for index in 0..self.children.len() {
            let stretches = self.stretches(&self.children[index]);
            let child = &mut self.children[index];
            let measured = child.measure(cx, proposal);
            let flex = child.flex(axis);
            let main = if flex > 0.0 {
                leftover * flex / total_flex
            } else {
                axis.of(measured)
            };
            let (cross, offset) = if stretches {
                (inner_cross, 0.0)
            } else {
                let cross = axis.cross().of(measured).min(inner_cross);
                let offset = match self.align {
                    Align::Start | Align::Stretch => 0.0,
                    Align::Center => (inner_cross - cross) / 2.0,
                    Align::End => inner_cross - cross,
                };
                (cross, offset)
            };
            child.arrange(
                cx,
                axis.bounds(position, cross_start + offset, axis.size(main, cross)),
            );
            position += main + self.spacing;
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
            .filter(|child| axis == self.axis || !child.widget().main_axis_only())
            .map(|child| child.flex(axis))
            .fold(0.0, f32::max)
    }
}

/// Empty space that grows along its stack's axis, pushing its neighbors apart.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spacer;

/// A flexible gap; see [`Spacer`].
pub const fn spacer() -> Spacer {
    Spacer
}

impl<M> Widget<M> for Spacer {
    fn measure(&mut self, _cx: &mut LayoutCx<'_>, _available: Size) -> Size {
        Size::ZERO
    }

    fn paint(&self, _cx: &mut PaintCx<'_>) {}

    fn flex(&self, _axis: Axis) -> f32 {
        1.0
    }

    fn main_axis_only(&self) -> bool {
        true
    }
}
