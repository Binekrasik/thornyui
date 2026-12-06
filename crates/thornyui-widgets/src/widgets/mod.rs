//! The built-in widgets and the functions that make them.
mod button;
mod carousel;
mod container;
mod drag_area;
mod grid;
mod layers;
mod list_view;
mod media;
mod range;
mod scroll_view;
mod stack;
mod text;
mod text_area;
mod text_input;
mod title_bar;
mod toggle;
mod virtual_list;
mod window_button;

pub use button::{Button, button};
pub use carousel::{Carousel, carousel};
pub use container::{Container, Insets, container};
pub use drag_area::{DragArea, drag_area};
pub use grid::{Grid, ZStack, grid, zstack};
pub use layers::{Layer, Layers, Placement, Side, layers};
pub use list_view::{ListView, list_view};
pub use media::{Canvas, Fit, IconView, ImageView, Painter, canvas, icon, image};
pub use range::{ProgressBar, Slider, Spinner, progress_bar, slider, spinner};
pub use scroll_view::{ScrollView, scroll_view};
pub use stack::{Align, Spacer, Stack, hstack, spacer, vstack};
pub use text::{Text, multiline_text, text};
pub use text_area::{TextArea, text_area};
pub use text_input::{TextInput, text_input};
pub use title_bar::{TitleAlign, TitleBar, WindowControls, title_bar};
pub use toggle::{Checkbox, Radio, Switch, checkbox, radio, switch};
pub use virtual_list::{VirtualList, virtual_list};
pub use window_button::{WindowButton, WindowControl, window_button};

use crate::ui::{Element, PaintCx};
use thornyui::{
    Bounds, FontWeight, Rgba, TextAlign as LayoutAlign, TextStyle, TextWrap, theme::LINE_HEIGHT,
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
    ScrollView<M>,
    ListView<M>,
    Carousel<M>,
    Container<M>,
    Button<M> where Clone,
    Layers<M> where Clone,
    TextInput<M> where Clone,
    TextArea<M> where Clone,
    DragArea<M>,
    WindowButton,
    VirtualList<M>,
    Checkbox<M>,
    Radio<M> where Clone,
    Switch<M>,
    Slider<M>,
    ProgressBar,
    Spinner,
    ZStack<M>,
    Grid<M>,
    IconView,
    ImageView,
    Canvas,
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
    if content.is_empty() {
        return;
    }
    let theme = cx.theme();
    let style = TextStyle {
        size: theme.text(size),
        weight,
        wrap: TextWrap::None,
        align: match align {
            TextAlign::Start => LayoutAlign::Start,
            TextAlign::Center => LayoutAlign::Center,
        },
        direction: theme.direction,
        max_lines: Some(1),
        line_height: LINE_HEIGHT,
    };
    let (scene, text) = cx.scene_and_text();
    let layout = text.layout_text(content, &style, Some(bounds.width), scene.scale());
    let y = bounds.y + (bounds.height - layout.line_height()) / 2.0;
    scene.push_clip(bounds);
    scene.text_layout(&layout, bounds.x, y, color);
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
