//! The built-in widgets and the functions that make them.
mod button;
mod drag_area;
mod stack;
mod text;
mod text_input;
mod title_bar;
mod window_button;

pub use button::{Button, button};
pub use drag_area::{DragArea, drag_area};
pub use stack::{Align, Spacer, Stack, hstack, spacer, vstack};
pub use text::{Text, text};
pub use text_input::{TextInput, text_input};
pub use title_bar::{TitleAlign, TitleBar, WindowControls, title_bar};
pub use window_button::{WindowButton, WindowControl, window_button};

use crate::ui::{Element, PaintCx};
use thornyui::{
    Bounds, Rgba,
    text::{FontWeight, fit_text},
    theme::LINE_HEIGHT,
};

macro_rules! into_element {
    ($($widget:ident $(<$message:ident>)? $(where $bound:path)?),* $(,)?) => {$(
        impl<M $(: $bound)?> From<$widget $(<$message>)?> for Element<M>
        where
            M: 'static,
        {
            fn from(widget: $widget $(<$message>)?) -> Self {
                Element::new(widget)
            }
        }
    )*};
}

into_element!(
    Text,
    Spacer,
    Stack<M>,
    Button<M> where Clone,
    TextInput<M> where Clone,
    DragArea<M>,
    WindowButton,
);

/// Where a line of text sits horizontally in its bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextAlign {
    /// The start edge of the theme's direction.
    Start,
    /// Centered.
    Center,
}

/// Draws one line of text vertically centered in `bounds`, ending in an ellipsis if it is too
/// wide.
pub(crate) fn draw_line(
    cx: &mut PaintCx<'_>,
    bounds: Bounds,
    content: &str,
    size: f32,
    weight: FontWeight,
    color: Rgba,
    align: TextAlign,
) {
    let theme = cx.theme();
    let size = theme.text(size);
    let (scene, text) = cx.scene_and_text();
    let fitted = fit_text(content, bounds.width, |candidate| {
        text.measure(candidate, size, weight)
    });
    if fitted.is_empty() {
        return;
    }
    let shaped = text.shape(&fitted, size, weight, scene.scale());
    let x = match align {
        TextAlign::Center => bounds.x + (bounds.width - shaped.width()) / 2.0,
        TextAlign::Start if theme.is_rtl() => bounds.right() - shaped.width(),
        TextAlign::Start => bounds.x,
    };
    let y = bounds.y + (bounds.height - size * LINE_HEIGHT) / 2.0;
    scene.push_clip(bounds);
    scene.text(&shaped, x, y, color);
    scene.pop_clip();
}

/// Builds a vertical stack from widgets and elements: `vstack![text("Name"), button("OK")]`.
#[macro_export]
macro_rules! vstack {
    ($($child:expr),* $(,)?) => {
        $crate::widgets::vstack([$($crate::Element::from($child)),*])
    };
}

/// Builds a horizontal stack from widgets and elements: `hstack![button("OK"), button("Cancel")]`.
#[macro_export]
macro_rules! hstack {
    ($($child:expr),* $(,)?) => {
        $crate::widgets::hstack([$($crate::Element::from($child)),*])
    };
}
