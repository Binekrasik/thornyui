//! In-window layers: dialogs, dropdowns, tooltips and toasts drawn over the rest of the view.
use crate::{
    event::{Event, Key, PointerButton},
    ui::{Element, EventCx, LayoutCx, PaintCx, Size, Status, Widget, tree},
    widgets::Align,
};
use thornyui::{Bounds, rgba};

/// Where a [`Layer`] sits over the base view.
#[derive(Clone, Debug, PartialEq)]
pub enum Placement {
    /// Over the whole base, like a drawer or a full-window sheet.
    Fill,
    /// At its measured size, in the middle, like a dialog.
    Center,
    /// At its measured size, aligned in the base along each axis, `margin` logical pixels in
    /// from the edges, like a toast in a corner.
    Align {
        /// Horizontal alignment; [`Align::Stretch`] spans the width.
        x: Align,
        /// Vertical alignment; [`Align::Stretch`] spans the height.
        y: Align,
        /// Space kept from the base's edges.
        margin: f32,
    },
    /// Next to the element named `to` in the base or a lower layer, like a dropdown list or a
    /// tooltip. The layer moves to the other side when it does not fit, and slides to stay inside
    /// the base. It does not show while no element has the name.
    Anchored {
        /// The automation name of the element to sit next to.
        to: String,
        /// Which side of that element.
        side: Side,
        /// Space between the element and the layer.
        gap: f32,
    },
    /// At its measured size with its top-left corner at a point, like a context menu at the
    /// pointer. It slides to stay inside the base.
    At {
        /// Horizontal position in window coordinates.
        x: f32,
        /// Vertical position in window coordinates.
        y: f32,
    },
}

/// A side of an anchor element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    /// Under it, starting at its left edge.
    #[default]
    Below,
    /// Over it, starting at its left edge.
    Above,
    /// To its left, starting at its top edge.
    Left,
    /// To its right, starting at its top edge.
    Right,
}

/// Content drawn over a [`Layers`] base.
pub struct Layer<M> {
    content: Element<M>,
    placement: Placement,
    modal: bool,
    scrim: bool,
    on_dismiss: Option<M>,
}

impl<M> Layer<M> {
    /// `content` at `placement`, not modal, with no scrim and no dismissal.
    pub fn new(content: impl Into<Element<M>>, placement: Placement) -> Self {
        Self {
            content: content.into(),
            placement,
            modal: false,
            scrim: false,
            on_dismiss: None,
        }
    }

    /// Makes the layer modal: the base and lower layers stop taking the pointer and keyboard
    /// focus, and focus moves into the layer. Modal layers dim what is under them unless
    /// [`Layer::scrim`] turns that off.
    #[must_use]
    pub const fn modal(mut self) -> Self {
        self.modal = true;
        self.scrim = true;
        self
    }

    /// Whether to dim what is under the layer.
    #[must_use]
    pub const fn scrim(mut self, scrim: bool) -> Self {
        self.scrim = scrim;
        self
    }

    /// Sends `message` when the user dismisses the layer, by pressing Escape or clicking
    /// outside it. The click goes no further. Only the topmost dismissible layer is dismissed at
    /// a time, and only the application removes it, by leaving it out of the next view.
    #[must_use]
    pub fn on_dismiss(mut self, message: M) -> Self {
        self.on_dismiss = Some(message);
        self
    }
}

/// A base view with layers drawn over it, topmost last.
///
/// Layers are part of the view like any other element, so the application opens one by adding
/// it and closes it by leaving it out. They need no window of their own, so they work in every
/// kind of window and on hosts without popup surfaces.
///
/// ```
/// use thornyui_widgets::{
///     Element,
///     widgets::{Layer, Placement, button, layers, text},
/// };
///
/// #[derive(Clone)]
/// enum Message { Open, Close }
///
/// fn view(open: bool) -> Element<Message> {
///     let mut view = layers(button("Settings…").on_press(Message::Open));
///     if open {
///         view = view.layer(
///             Layer::new(text("Settings"), Placement::Center)
///                 .modal()
///                 .on_dismiss(Message::Close),
///         );
///     }
///     view.into()
/// }
/// # let _ = view(true);
/// ```
pub struct Layers<M> {
    /// The base, then each layer's content.
    children: Vec<Element<M>>,
    layers: Vec<LayerInfo<M>>,
}

struct LayerInfo<M> {
    placement: Placement,
    modal: bool,
    scrim: bool,
    on_dismiss: Option<M>,
    /// Whether the layer showed at the last layout; anchored layers hide without an anchor.
    shown: bool,
}

/// `base` with no layers yet; add them with [`Layers::layer`].
pub fn layers<M>(base: impl Into<Element<M>>) -> Layers<M> {
    Layers {
        children: vec![base.into()],
        layers: Vec::new(),
    }
}

/// How dark a modal layer's scrim makes what is under it.
const SCRIM: u32 = 0x0000_0066;

impl<M> Layers<M> {
    /// Adds `layer` over the base and the layers already added.
    #[must_use]
    pub fn layer(mut self, layer: Layer<M>) -> Self {
        self.children.push(layer.content);
        self.layers.push(LayerInfo {
            placement: layer.placement,
            modal: layer.modal,
            scrim: layer.scrim,
            on_dismiss: layer.on_dismiss,
            shown: true,
        });
        self
    }

    /// The index in `children` of the topmost modal layer's content.
    fn top_modal(&self) -> Option<usize> {
        self.layers
            .iter()
            .rposition(|layer| layer.modal)
            .map(|index| index + 1)
    }

    /// The index in `layers` of the topmost layer that can be dismissed.
    fn top_dismissible(&self) -> Option<usize> {
        self.layers
            .iter()
            .rposition(|layer| layer.on_dismiss.is_some() && layer.shown)
    }

    /// Where the element named `name` sits in the base or a layer below `layer`.
    fn anchor(&self, name: &str, layer: usize) -> Option<Bounds> {
        self.children[..=layer]
            .iter()
            .rev()
            .find_map(|child| tree::find_named(&child.node, name))
            .map(|node| node.bounds)
    }
}

impl<M: Clone + 'static> Layers<M> {
    fn dismiss(&self, cx: &mut EventCx<'_, M>) -> Status {
        match self
            .top_dismissible()
            .and_then(|index| self.layers[index].on_dismiss.clone())
        {
            Some(message) => {
                cx.emit(message);
                Status::Handled
            }
            None => Status::Ignored,
        }
    }

    /// Dismisses the topmost dismissible layer when a press lands outside it.
    /// Dismisses the topmost dismissible layer when a press at `(x, y)` lands outside it. A
    /// press on the layer's own background or text, which no widget takes, stays inside.
    fn press_outside(&self, cx: &mut EventCx<'_, M>, x: f32, y: f32) -> Status {
        let Some(index) = self.top_dismissible() else {
            return Status::Ignored;
        };
        let content = &self.children[index + 1].node;
        if content.reach.contains(x, y) || tree::find(content, cx.target()).is_some() {
            return Status::Ignored;
        }
        self.dismiss(cx)
    }

    fn escape(&self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        match event {
            Event::Key(key) if key.pressed && key.key == Key::Escape => self.dismiss(cx),
            _ => Status::Ignored,
        }
    }
}

impl<M: Clone + 'static> Widget<M> for Layers<M> {
    fn children(&self) -> &[Element<M>] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.children
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        self.children[0].measure(cx, available)
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.children[0].arrange(cx, bounds);
        for index in 0..self.layers.len() {
            let placement = self.layers[index].placement.clone();
            let available = Size::new(bounds.width, bounds.height);
            let placed = match &placement {
                Placement::Fill => Some(bounds),
                Placement::Center => {
                    let size = fit(self.children[index + 1].measure(cx, available), bounds);
                    Some(Bounds::new(
                        bounds.x + (bounds.width - size.width) / 2.0,
                        bounds.y + (bounds.height - size.height) / 2.0,
                        size.width,
                        size.height,
                    ))
                }
                &Placement::Align { x, y, margin } => {
                    let inner = bounds.inset(margin, margin);
                    let room = Size::new(inner.width, inner.height);
                    let size = fit(self.children[index + 1].measure(cx, room), inner);
                    let (left, width) = align(x, inner.x, inner.width, size.width);
                    let (top, height) = align(y, inner.y, inner.height, size.height);
                    Some(Bounds::new(left, top, width, height))
                }
                Placement::Anchored { to, side, gap } => self.anchor(to, index).map(|anchor| {
                    let size = fit(self.children[index + 1].measure(cx, available), bounds);
                    anchored(anchor, size, *side, *gap, bounds)
                }),
                &Placement::At { x, y } => {
                    let size = fit(self.children[index + 1].measure(cx, available), bounds);
                    Some(slide(Bounds::new(x, y, size.width, size.height), bounds))
                }
            };
            self.layers[index].shown = placed.is_some();
            // A hidden layer keeps an empty box away from the pointer.
            let placed = placed.unwrap_or(Bounds::new(bounds.x, bounds.y, 0.0, 0.0));
            self.children[index + 1].arrange(cx, placed);
        }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let bounds = cx.bounds();
        let covered = self.inert_children();
        for (index, content) in self.children.iter().enumerate() {
            if let Some(layer) = index.checked_sub(1).map(|index| &self.layers[index]) {
                if !layer.shown {
                    continue;
                }
                if layer.scrim {
                    cx.scene().fill(bounds, rgba(SCRIM));
                }
            }
            if index < covered {
                cx.paint_covered(content);
            } else {
                content.paint(cx);
            }
        }
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        match event {
            // Only a press outside every live element reaches the layers themselves.
            Event::PointerPressed {
                x,
                y,
                button: PointerButton::Left,
                ..
            } => self.press_outside(cx, *x, *y),
            Event::Key(_) => self.escape(cx, event),
            _ => Status::Ignored,
        }
    }

    fn capture(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        match event {
            Event::PointerPressed { x, y, .. } => self.press_outside(cx, *x, *y),
            _ => Status::Ignored,
        }
    }

    fn bubble(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        self.escape(cx, event)
    }

    fn flex(&self, axis: crate::ui::Axis) -> f32 {
        self.children[0].flex(axis)
    }

    fn interactive(&self) -> bool {
        self.top_modal().is_some() || self.top_dismissible().is_some()
    }

    fn inert_children(&self) -> usize {
        self.top_modal().unwrap_or(0)
    }
}

/// `size` limited to the extents of `bounds`.
fn fit(size: Size, bounds: Bounds) -> Size {
    Size::new(size.width.min(bounds.width), size.height.min(bounds.height))
}

/// The start and extent of a box of `extent` aligned in `room` starting at `start`.
fn align(align: Align, start: f32, room: f32, extent: f32) -> (f32, f32) {
    match align {
        Align::Start => (start, extent),
        Align::Center => (start + (room - extent) / 2.0, extent),
        Align::End => (start + room - extent, extent),
        Align::Stretch => (start, room),
    }
}

/// `placed` moved the least distance that puts it inside `bounds`, where it fits.
fn slide(placed: Bounds, bounds: Bounds) -> Bounds {
    let x = placed.x.min(bounds.right() - placed.width).max(bounds.x);
    let y = placed.y.min(bounds.bottom() - placed.height).max(bounds.y);
    Bounds::new(x, y, placed.width, placed.height)
}

/// A box of `extent` on `side` of `anchor`, flipped to the other side when it does not fit in
/// `bounds` there but does on the other, and slid to stay inside `bounds`.
fn anchored(anchor: Bounds, extent: Size, side: Side, gap: f32, bounds: Bounds) -> Bounds {
    let below = Bounds::new(anchor.x, anchor.bottom() + gap, extent.width, extent.height);
    let above = Bounds::new(
        anchor.x,
        anchor.y - gap - extent.height,
        extent.width,
        extent.height,
    );
    let right = Bounds::new(anchor.right() + gap, anchor.y, extent.width, extent.height);
    let left = Bounds::new(
        anchor.x - gap - extent.width,
        anchor.y,
        extent.width,
        extent.height,
    );
    let inside = |placed: Bounds| {
        placed.x >= bounds.x
            && placed.y >= bounds.y
            && placed.right() <= bounds.right()
            && placed.bottom() <= bounds.bottom()
    };
    let (wanted, other) = match side {
        Side::Below => (below, above),
        Side::Above => (above, below),
        Side::Right => (right, left),
        Side::Left => (left, right),
    };
    let chosen = if !inside(wanted) && inside(other) {
        other
    } else {
        wanted
    };
    slide(chosen, bounds)
}

#[cfg(test)]
mod tests {
    use super::{Side, anchored};
    use crate::ui::Size;
    use thornyui::Bounds;

    #[test]
    fn anchored_layers_flip_and_slide_to_fit() {
        let window = Bounds::new(0.0, 0.0, 200.0, 200.0);
        let button = Bounds::new(150.0, 20.0, 40.0, 20.0);
        let below = anchored(button, Size::new(100.0, 50.0), Side::Below, 4.0, window);
        assert_eq!(below, Bounds::new(100.0, 44.0, 100.0, 50.0), "slid left");
        let low = Bounds::new(10.0, 170.0, 40.0, 20.0);
        let flipped = anchored(low, Size::new(100.0, 50.0), Side::Below, 4.0, window);
        assert_eq!(
            flipped,
            Bounds::new(10.0, 116.0, 100.0, 50.0),
            "flipped above"
        );
    }
}
