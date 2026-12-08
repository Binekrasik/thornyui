//! A box around one child: padding, size limits, alignment and a background.
use crate::{
    ui::{Axis, Element, LayoutCx, PaintCx, Size, Widget},
    widgets::Align,
};
use thornyui::{
    Bounds, Quad, Rgba,
    controls::drop_shadow,
    geometry::coordinate,
    theme::{CARD_RADIUS, PANEL_RADIUS},
};

/// A themed surface a box draws behind its child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    /// The card fill with the outline, for a group of controls.
    Card,
    /// The menu fill with the outline and a soft shadow, for a dialog.
    Dialog,
}

/// How far a dialog's shadow fades out past its edges.
const DIALOG_SHADOW: f32 = 40.0;

/// Space inside each edge of a box, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    /// Above the content.
    pub top: f32,
    /// Right of the content.
    pub right: f32,
    /// Below the content.
    pub bottom: f32,
    /// Left of the content.
    pub left: f32,
}

impl Insets {
    /// The same space on every edge.
    pub const fn all(inset: f32) -> Self {
        Self {
            top: inset,
            right: inset,
            bottom: inset,
            left: inset,
        }
    }

    /// `vertical` above and below, `horizontal` left and right.
    pub const fn symmetric(vertical: f32, horizontal: f32) -> Self {
        Self {
            top: vertical,
            right: horizontal,
            bottom: vertical,
            left: horizontal,
        }
    }

    const fn horizontal(self) -> f32 {
        self.left + self.right
    }

    const fn vertical(self) -> f32 {
        self.top + self.bottom
    }
}

impl From<f32> for Insets {
    fn from(inset: f32) -> Self {
        Self::all(inset)
    }
}

/// Lower and upper limits of one extent; an exact size sets both.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Limits {
    min: f32,
    max: f32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            min: 0.0,
            max: f32::INFINITY,
        }
    }
}

impl Limits {
    fn clamp(self, extent: f32) -> f32 {
        extent.max(self.min).min(self.max.max(self.min))
    }
}

/// One child in a box with padding, size limits, alignment, and optionally a background,
/// border and rounded corners.
pub struct Container<M> {
    child: Vec<Element<M>>,
    padding: Insets,
    width: Limits,
    height: Limits,
    align_x: Align,
    align_y: Align,
    background: Option<Rgba>,
    border: Option<(f32, Rgba)>,
    radius: f32,
    surface: Option<Surface>,
    clip: bool,
    flex: f32,
}

/// `child` in a box that fits it, with no padding, background or limits yet.
pub fn container<M>(child: impl Into<Element<M>>) -> Container<M> {
    Container {
        child: vec![child.into()],
        padding: Insets::default(),
        width: Limits::default(),
        height: Limits::default(),
        align_x: Align::Stretch,
        align_y: Align::Stretch,
        background: None,
        border: None,
        radius: 0.0,
        surface: None,
        clip: false,
        flex: 0.0,
    }
}

impl<M> Container<M> {
    /// Space between the box's edges and its child.
    #[must_use]
    pub fn padding(mut self, padding: impl Into<Insets>) -> Self {
        self.padding = padding.into();
        self
    }

    /// An exact width.
    #[must_use]
    pub const fn width(mut self, width: f32) -> Self {
        self.width = Limits {
            min: width,
            max: width,
        };
        self
    }

    /// An exact height.
    #[must_use]
    pub const fn height(mut self, height: f32) -> Self {
        self.height = Limits {
            min: height,
            max: height,
        };
        self
    }

    /// The narrowest the box gets.
    #[must_use]
    pub const fn min_width(mut self, width: f32) -> Self {
        self.width.min = width;
        self
    }

    /// The widest the box gets.
    #[must_use]
    pub const fn max_width(mut self, width: f32) -> Self {
        self.width.max = width;
        self
    }

    /// The shortest the box gets.
    #[must_use]
    pub const fn min_height(mut self, height: f32) -> Self {
        self.height.min = height;
        self
    }

    /// The tallest the box gets.
    #[must_use]
    pub const fn max_height(mut self, height: f32) -> Self {
        self.height.max = height;
        self
    }

    /// Where the child sits horizontally when the box is wider than it; it stretches by
    /// default.
    #[must_use]
    pub const fn align_x(mut self, align: Align) -> Self {
        self.align_x = align;
        self
    }

    /// Where the child sits vertically when the box is taller than it; it stretches by default.
    #[must_use]
    pub const fn align_y(mut self, align: Align) -> Self {
        self.align_y = align;
        self
    }

    /// Centers the child both ways.
    #[must_use]
    pub const fn center(self) -> Self {
        self.align_x(Align::Center).align_y(Align::Center)
    }

    /// Fills the box behind the child.
    #[must_use]
    pub const fn background(mut self, color: Rgba) -> Self {
        self.background = Some(color);
        self
    }

    /// Outlines the box inside its edges.
    #[must_use]
    pub const fn border(mut self, width: f32, color: Rgba) -> Self {
        self.border = Some((width, color));
        self
    }

    /// Rounds the background's and border's corners.
    #[must_use]
    pub const fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// Draws the box as a card that groups controls: the theme's card fill and outline with
    /// rounded corners. A background, border or radius set as well takes precedence.
    #[must_use]
    pub const fn card(mut self) -> Self {
        self.surface = Some(Surface::Card);
        self
    }

    /// Draws the box as a dialog: the theme's menu fill and outline, rounded corners and a soft
    /// shadow around it, for content shown over the rest of the view in a
    /// [`layers`](super::layers) layer. A background, border or radius set as well takes
    /// precedence.
    #[must_use]
    pub const fn dialog(mut self) -> Self {
        self.surface = Some(Surface::Dialog);
        self
    }

    /// Clips the child to the box.
    #[must_use]
    pub const fn clip(mut self, clip: bool) -> Self {
        self.clip = clip;
        self
    }

    /// Makes the box take a share of the leftover space in its stack; see
    /// [`Widget::flex`].
    #[must_use]
    pub const fn flex(mut self, flex: f32) -> Self {
        self.flex = flex;
        self
    }

    fn limits(&self, axis: Axis) -> Limits {
        match axis {
            Axis::Horizontal => self.width,
            Axis::Vertical => self.height,
        }
    }
}

impl<M> Widget<M> for Container<M> {
    fn children(&self) -> &[Element<M>] {
        &self.child
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.child
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let padding = self.padding;
        let width = self.width.max.min(available.width);
        let height = self.height.max.min(available.height);
        let proposal = Size::new(
            (width - padding.horizontal()).max(0.0),
            (height - padding.vertical()).max(0.0),
        );
        let child = self.child[0].measure(cx, proposal);
        let size = Size::new(
            self.width.clamp(child.width + padding.horizontal()),
            self.height.clamp(child.height + padding.vertical()),
        );
        Size::new(
            size.width.min(available.width.max(self.width.min)),
            size.height.min(available.height.max(self.height.min)),
        )
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        let padding = self.padding;
        let inner = Bounds::new(
            bounds.x + padding.left,
            bounds.y + padding.top,
            (bounds.width - padding.horizontal()).max(0.0),
            (bounds.height - padding.vertical()).max(0.0),
        );
        let measured = self.child[0].measure(cx, Size::new(inner.width, inner.height));
        let rtl = cx.theme().direction.is_rtl();
        let align_x = match (self.align_x, rtl) {
            (Align::Start, true) => Align::End,
            (Align::End, true) => Align::Start,
            (align, _) => align,
        };
        let (x, width) = place(align_x, inner.x, inner.width, measured.width);
        let (y, height) = place(self.align_y, inner.y, inner.height, measured.height);
        self.child[0].arrange(cx, Bounds::new(x, y, width, height));
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let bounds = cx.bounds();
        let theme = cx.theme();
        let (fill, border, radius) = match self.surface {
            Some(surface) => {
                let (fill, radius) = match surface {
                    Surface::Card => (theme.card_fill, CARD_RADIUS),
                    Surface::Dialog => (theme.menu_fill, PANEL_RADIUS),
                };
                let radius = if self.radius > 0.0 {
                    self.radius
                } else {
                    coordinate(radius)
                };
                if surface == Surface::Dialog {
                    drop_shadow(cx.scene(), bounds, radius, DIALOG_SHADOW);
                }
                (
                    Some(self.background.unwrap_or(fill)),
                    Some(self.border.unwrap_or((1.0, theme.outline))),
                    radius,
                )
            }
            None => (self.background, self.border, self.radius),
        };
        if fill.is_some() || border.is_some() {
            let mut quad = Quad::filled(bounds, fill.unwrap_or(Rgba::TRANSPARENT)).rounded(radius);
            if let Some((width, color)) = border {
                quad = quad.border(width, color);
            }
            cx.scene().quad(quad);
        }
        if self.clip {
            cx.scene().push_clip(bounds);
        }
        self.child[0].paint(cx);
        if self.clip {
            cx.scene().pop_clip();
        }
    }

    fn flex(&self, axis: Axis) -> f32 {
        let fixed = self.limits(axis);
        if fixed.min >= fixed.max {
            return 0.0;
        }
        self.flex.max(self.child[0].flex(axis))
    }

    fn shrink(&self, axis: Axis) -> f32 {
        if self.limits(axis).min > 0.0 {
            0.0
        } else {
            self.child[0].shrink(axis)
        }
    }

    fn main_axis_only(&self) -> bool {
        self.child[0].main_axis_only()
    }

    fn clips_children(&self) -> bool {
        self.clip
    }
}

/// The start and extent of a box of `extent` placed in `room` from `start` by `align`.
fn place(align: Align, start: f32, room: f32, extent: f32) -> (f32, f32) {
    let extent = extent.min(room);
    match align {
        Align::Start => (start, extent),
        Align::Center => (start + (room - extent) / 2.0, extent),
        Align::End => (start + room - extent, extent),
        Align::Stretch => (start, room),
    }
}
