use crate::{
    event::Event,
    ui::{Axis, Element, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
    window::drag_event,
};
use thornyui::Bounds;

/// A region that moves the window: dragging it with the primary button moves the window, a
/// double click maximizes or restores it, and a secondary click opens the window system's window
/// menu.
///
/// Interactive widgets inside it, such as buttons, keep their own behavior; the rest of the
/// region, text included, moves the window. Use it to build a custom title bar, or to let the
/// user grab the window anywhere in a frameless one.
pub struct DragArea<M> {
    child: Vec<Element<M>>,
}

/// A drag area around `child`, sized as `child` is. Pass a [`spacer`](super::spacer) for an
/// empty region that fills the space left in a stack.
pub fn drag_area<M>(child: impl Into<Element<M>>) -> DragArea<M> {
    DragArea {
        child: vec![child.into()],
    }
}

impl<M> Widget<M> for DragArea<M> {
    fn children(&self) -> &[Element<M>] {
        &self.child
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.child
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        self.child[0].measure(cx, available)
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.child[0].arrange(cx, bounds);
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        self.child[0].paint(cx);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        drag_event(cx, event)
    }

    fn flex(&self, axis: Axis) -> f32 {
        self.child[0].flex(axis)
    }

    fn main_axis_only(&self) -> bool {
        self.child[0].widget().main_axis_only()
    }

    fn interactive(&self) -> bool {
        true
    }

    fn retains_focus(&self) -> bool {
        true
    }
}
