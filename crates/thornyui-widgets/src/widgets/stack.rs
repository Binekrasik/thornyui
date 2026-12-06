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
/// [`spacer`] and [`text_input`](super::text_input), which share the space left over. When
/// the children do not fit, those that [shrink](Widget::shrink), such as text that wraps or
/// truncates, give up space in proportion to their shrink factor and size, and are measured again
/// at the size they keep, so wrapping text grows taller instead of overflowing. Across the axis,
/// children follow the stack's [`Align`], and flexible ones stretch.
///
/// In a right-to-left theme a horizontal stack places its first child at the right edge, and
/// [`Align::Start`] and [`Align::End`] of a vertical stack swap sides, unless
/// [`Stack::mirror`] turns that off.
pub struct Stack<M> {
    axis: Axis,
    children: Vec<Element<M>>,
    spacing: f32,
    padding: f32,
    align: Align,
    mirror: bool,
}

/// Children stacked top to bottom, 8 logical pixels apart.
pub fn vstack<M>(children: impl IntoIterator<Item = Element<M>>) -> Stack<M> {
    Stack::new(Axis::Vertical, children)
}

/// Children placed left to right, 8 logical pixels apart.
pub fn hstack<M>(children: impl IntoIterator<Item = Element<M>>) -> Stack<M> {
    Stack::new(Axis::Horizontal, children)
}

/// How a stack divides its main axis among its children.
struct Plan {
    /// Each child's extent along the axis.
    main: Vec<f32>,
    /// Each child's measured extent across the axis.
    cross: Vec<f32>,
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
            mirror: true,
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

    /// Whether the stack follows a right-to-left theme by mirroring; on by default.
    #[must_use]
    pub const fn mirror(mut self, mirror: bool) -> Self {
        self.mirror = mirror;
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
            || (child.flex(self.axis.cross()) > 0.0 && !child.main_axis_only())
    }

    /// Measures every child and decides its extent along the axis within `room`, which may be
    /// infinite, with `cross` across it.
    fn plan(&mut self, cx: &mut LayoutCx<'_>, room: f32, cross: f32) -> Plan {
        let axis = self.axis;
        let count = self.children.len();
        let mut main = vec![0.0_f32; count];
        let mut crosses = vec![0.0_f32; count];
        let unbounded = axis.size(f32::INFINITY, cross);
        let mut fixed = 0.0_f32;
        let mut total_flex = 0.0_f32;
        for (index, child) in self.children.iter_mut().enumerate() {
            let flex = child.flex(axis);
            if flex > 0.0 {
                total_flex += flex;
                continue;
            }
            let size = child.measure(cx, unbounded);
            main[index] = axis.of(size);
            crosses[index] = axis.cross().of(size);
            fixed += main[index];
        }
        // Children that shrink give up what does not fit, the larger ones more, and are measured
        // again at what they keep so wrapping text can grow across the axis.
        let overflow = fixed - room;
        if room.is_finite() && overflow > 0.0 {
            let weights: Vec<f32> = self
                .children
                .iter()
                .zip(&main)
                .map(|(child, &extent)| {
                    if child.flex(axis) > 0.0 {
                        0.0
                    } else {
                        child.shrink(axis).max(0.0) * extent
                    }
                })
                .collect();
            let total: f32 = weights.iter().sum();
            if total > 0.0 {
                for (index, child) in self.children.iter_mut().enumerate() {
                    if weights[index] <= 0.0 {
                        continue;
                    }
                    let kept = (main[index] - overflow * weights[index] / total).max(0.0);
                    let size = child.measure(cx, axis.size(kept, cross));
                    main[index] = axis.of(size).min(kept);
                    crosses[index] = axis.cross().of(size);
                }
            }
        }
        if total_flex > 0.0 {
            let used: f32 = main.iter().sum();
            let leftover = (room - used).max(0.0);
            for (index, child) in self.children.iter_mut().enumerate() {
                let flex = child.flex(axis);
                if flex <= 0.0 {
                    continue;
                }
                let share = if leftover.is_finite() {
                    leftover * flex / total_flex
                } else {
                    f32::INFINITY
                };
                let size = child.measure(cx, axis.size(share, cross));
                main[index] = if share.is_finite() {
                    share
                } else {
                    axis.of(size)
                };
                crosses[index] = axis.cross().of(size);
            }
        }
        Plan {
            main,
            cross: crosses,
        }
    }

    /// Whether the stack lays out right to left.
    fn mirrored(&self, cx: &LayoutCx<'_>) -> bool {
        self.mirror && cx.theme().direction.is_rtl()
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
        let room = (axis.of(available) - 2.0 * padding - self.gaps()).max(0.0);
        let plan = self.plan(cx, room, inner_cross);
        let flexible = self.children.iter().any(|child| child.flex(axis) > 0.0);
        let stretching = self.children.iter().any(|child| self.stretches(child));
        let mut main = plan.main.iter().sum::<f32>() + self.gaps() + 2.0 * padding;
        let mut cross = plan.cross.iter().copied().fold(0.0, f32::max) + 2.0 * padding;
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
        let inner_size = Size::new(inner.width, inner.height);
        let inner_main = axis.of(inner_size);
        let inner_cross = axis.cross().of(inner_size);
        let plan = self.plan(cx, (inner_main - self.gaps()).max(0.0), inner_cross);
        let mirrored = self.mirrored(cx);
        let align = match (self.align, mirrored && axis == Axis::Vertical) {
            (Align::Start, true) => Align::End,
            (Align::End, true) => Align::Start,
            (align, _) => align,
        };
        let mut position = axis.start(inner);
        let cross_start = axis.cross().start(inner);
        for index in 0..self.children.len() {
            let stretches = self.stretches(&self.children[index]);
            let main = plan.main[index];
            let (cross, offset) = if stretches {
                (inner_cross, 0.0)
            } else {
                let cross = plan.cross[index].min(inner_cross);
                let offset = match align {
                    Align::Start | Align::Stretch => 0.0,
                    Align::Center => (inner_cross - cross) / 2.0,
                    Align::End => inner_cross - cross,
                };
                (cross, offset)
            };
            let mut placed = axis.bounds(position, cross_start + offset, axis.size(main, cross));
            if mirrored && axis == Axis::Horizontal {
                placed.x = inner.x + inner.right() - placed.right();
            }
            self.children[index].arrange(cx, placed);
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
            .filter(|child| axis == self.axis || !child.main_axis_only())
            .map(|child| child.flex(axis))
            .fold(0.0, f32::max)
    }

    fn shrink(&self, axis: Axis) -> f32 {
        self.children
            .iter()
            .map(|child| child.shrink(axis))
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
