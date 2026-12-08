use super::{faded, levels};
use crate::{
    event::{Event, PointerButton},
    ui::{EventCx, LayoutCx, PaintCx, Size, Status, Widget},
    window::WindowRequest,
};
use thornyui::{
    Bounds, Glyph, Quad, Rgba, Theme, anim::lerp, controls::glyph, geometry::coordinate, rgba,
    theme::CONTROL_RADIUS,
};

/// The width of a window button's cell in a title bar.
pub(crate) const CONTROL_WIDTH: f32 = 36.0;
/// The side of the square a window button lights up.
const BUTTON: f32 = 32.0;
const GLYPH_SIZE: u32 = 16;

/// What a [`WindowButton`] does to the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowControl {
    /// Minimizes the window.
    Minimize,
    /// Maximizes a floating window and restores a maximized one. It shows the restore glyph
    /// while the window is maximized and does nothing in a window that cannot be resized.
    Maximize,
    /// Asks to close the window, which the application may refuse. Its hover lights up in the
    /// theme's destructive color.
    Close,
}

impl WindowControl {
    /// The minimize, maximize and close controls in their usual order.
    pub const ALL: [Self; 3] = [Self::Minimize, Self::Maximize, Self::Close];

    /// The request the control sends.
    pub const fn request(self) -> WindowRequest {
        match self {
            Self::Minimize => WindowRequest::Minimize,
            Self::Maximize => WindowRequest::ToggleMaximize,
            Self::Close => WindowRequest::Close,
        }
    }

    /// The automation name the built-in title bar gives the control.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Minimize => "title-bar.minimize",
            Self::Maximize => "title-bar.maximize",
            Self::Close => "title-bar.close",
        }
    }
}

/// A title bar button that minimizes, maximizes or closes the window.
///
/// It acts on a primary click released over it, like [`button`](super::button), but takes no
/// keyboard focus and leaves focus where it was. It draws a thin glyph and lights up a rounded
/// square under the pointer, centered in whatever cell its parent gives it.
#[derive(Clone, Copy, Debug)]
pub struct WindowButton {
    control: WindowControl,
    size: Option<Size>,
    /// Space at one end of the cell that the lit square keeps clear of, and whether that end
    /// is the end edge (the right in left-to-right languages) rather than the start.
    outer: Option<(f32, bool)>,
}

/// A button for `control`, 36 logical pixels wide and as tall as a control, or as large as its
/// parent arranges it.
pub const fn window_button(control: WindowControl) -> WindowButton {
    WindowButton {
        control,
        size: None,
        outer: None,
    }
}

impl WindowButton {
    /// The size the button asks for, instead of the default.
    #[must_use]
    pub const fn size(mut self, width: f32, height: f32) -> Self {
        self.size = Some(Size::new(width, height));
        self
    }

    /// The control.
    pub const fn control(&self) -> WindowControl {
        self.control
    }

    /// Keeps the lit square `margin` clear of the cell's end edge when `at_end`, or its start
    /// edge otherwise, for the outermost button of a title bar, whose cell reaches the bar's
    /// edge so the window's corner still presses it.
    pub(crate) const fn outer_margin(mut self, margin: f32, at_end: bool) -> Self {
        self.outer = Some((margin, at_end));
        self
    }
}

/// The color of a window button's glyph or the title, muted while the window is in the
/// background.
pub(crate) fn foreground(theme: &Theme, window_focused: bool) -> Rgba {
    if window_focused {
        theme.text_primary
    } else {
        theme.text_muted
    }
}

impl<M> Widget<M> for WindowButton {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let size = self
            .size
            .unwrap_or_else(|| Size::new(CONTROL_WIDTH, coordinate(cx.theme().control_height())));
        Size::new(
            size.width.min(available.width),
            size.height.min(available.height),
        )
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let bounds = cx.bounds();
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            // A title bar collapses the buttons it hides, such as maximize in a window that
            // cannot be resized.
            return;
        }
        let window = cx.window();
        let enabled = self.control != WindowControl::Maximize || window.resizable;
        let levels = if enabled {
            levels(cx)
        } else {
            thornyui::controls::Levels::default()
        };
        let mut cell = bounds;
        if let Some((margin, at_end)) = self.outer {
            let margin = margin.min(cell.width);
            if at_end == theme.is_rtl() {
                cell.x += margin;
            }
            cell.width -= margin;
        }
        let side = BUTTON.min(cell.width).min(cell.height);
        let square = Bounds::new(
            cell.x + (cell.width - side) / 2.0,
            cell.y + (cell.height - side) / 2.0,
            side,
            side,
        );
        let radius = coordinate(CONTROL_RADIUS);
        let close = self.control == WindowControl::Close;
        if levels.hover > 0.0 || levels.press > 0.0 {
            let (fill, strength) = if close {
                (theme.destructive, levels.hover.max(levels.press))
            } else {
                (theme.hover, levels.hover)
            };
            cx.scene()
                .quad(Quad::filled(square, faded(fill, strength)).rounded(radius));
            if levels.press > 0.0 {
                let shade = if close {
                    rgba(0x0000_0033)
                } else {
                    theme.selected
                };
                cx.scene()
                    .quad(Quad::filled(square, faded(shade, levels.press)).rounded(radius));
            }
        }
        let shape = match self.control {
            WindowControl::Minimize => Glyph::Minimize,
            WindowControl::Maximize if window.maximized => Glyph::Restore,
            WindowControl::Maximize => Glyph::Maximize,
            WindowControl::Close => Glyph::Close,
        };
        let mut color = foreground(theme, window.focused || levels.hover > 0.5);
        if close {
            color = lerp(color, rgba(0xffff_ffff), levels.hover);
        }
        if !enabled {
            color.alpha *= 0.4;
        }
        let (scene, glyphs) = cx.scene_and_glyphs();
        glyph(scene, glyphs, shape, square, GLYPH_SIZE, color);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        if self.control == WindowControl::Maximize && !cx.window().resizable {
            return Status::Ignored;
        }
        match event {
            Event::PointerPressed {
                button: PointerButton::Left,
                ..
            } => {
                cx.request_paint();
                Status::Handled
            }
            Event::PointerReleased {
                x,
                y,
                button: PointerButton::Left,
            } => {
                if cx.bounds().contains(*x, *y) {
                    cx.window_request(self.control.request());
                }
                cx.request_paint();
                Status::Handled
            }
            _ => Status::Ignored,
        }
    }

    fn interactive(&self) -> bool {
        true
    }

    fn retains_focus(&self) -> bool {
        true
    }
}
