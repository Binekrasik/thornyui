//! The built-in widgets and the functions that make them.
mod button;
mod carousel;
mod container;
mod drag_area;
mod grid;
mod layers;
mod list_view;
mod media;
mod motion;
mod progress;
mod scroll_view;
mod slider;
mod stack;
mod text;
mod text_area;
mod text_input;
mod title_bar;
mod toggle;
mod virtual_list;
mod window_button;

pub use button::{Button, button, icon_button};
pub use carousel::{Carousel, carousel};
pub use container::{Container, Insets, container};
pub use drag_area::{DragArea, drag_area};
pub use grid::{Grid, ZStack, grid, zstack};
pub use layers::{Layer, Layers, Placement, Side, layers};
pub use list_view::{ListView, list_view};
pub use media::{Canvas, Fit, IconView, ImageView, Painter, canvas, icon, image};
pub use motion::{DragPhase, DragUpdate, Enter, Motion, Pose, motion};
pub use progress::{ProgressBar, Spinner, progress_bar, spinner};
pub use scroll_view::{ScrollView, scroll_view};
pub use slider::{Rebound, SLIDER_REACH, Slider, SliderEnd, slider};
pub use stack::{Align, Spacer, Stack, hstack, spacer, vstack};
pub use text::{Text, heading, multiline_text, text};
pub use text_area::{TextArea, text_area};
pub use text_input::{TextInput, text_input};
pub use title_bar::{TitleAlign, TitleBar, WindowControls, title_bar};
pub use toggle::{Checkbox, Disclosure, Radio, Switch, checkbox, disclosure, radio, switch};
pub use virtual_list::{VirtualList, virtual_list};
pub use window_button::{WindowButton, WindowControl, window_button};

use crate::ui::{Element, PaintCx};
use thornyui::{
    Bounds, FontWeight, Glyphs, Icon, Rgba, Scene, TextAlign as LayoutAlign, TextStyle, TextWrap,
    anim::{Curve, Easing, Transition},
    controls::Levels,
    theme::LINE_HEIGHT,
};

/// The built-in controls' curve: an exponential ease-out that covers most of the way at once
/// and settles in a short tail.
pub(crate) const EMPHASIZED: Easing = Easing::Out(Curve::Expo);

/// How the built-in controls' hover and press overlays fade in and out.
pub(crate) const HOVER_FADE: Transition =
    Transition::timed(std::time::Duration::from_millis(150), EMPHASIZED);

/// How the built-in toggles move between on and off.
pub(crate) const TOGGLE_MOTION: Transition =
    Transition::timed(std::time::Duration::from_millis(350), EMPHASIZED);

/// How a focused text field's edge and a disclosure's chevrons fade.
pub(crate) const FOCUS_FADE: Transition =
    Transition::timed(std::time::Duration::from_millis(250), EMPHASIZED);

/// `color` with its alpha scaled by `level`, from 0 to 1.
pub(crate) fn faded(mut color: Rgba, level: f32) -> Rgba {
    color.alpha *= level.clamp(0.0, 1.0);
    color
}

/// How highlighted and pressed the element looks at this frame, fading between states. Keyboard
/// focus highlights it as hover does.
pub(crate) fn levels(cx: &mut PaintCx<'_>) -> Levels {
    let state = cx.control_state();
    let lit = state.hovered || state.focused;
    Levels {
        hover: cx.animate("hover", f32::from(u8::from(lit)), &HOVER_FADE),
        press: cx.animate("press", f32::from(u8::from(state.selected)), &HOVER_FADE),
    }
}

/// Draws `icon` `size` logical pixels square, centered in `bounds`, in `color`.
pub(crate) fn draw_icon(
    scene: &mut Scene,
    glyphs: &mut Glyphs,
    icon: Icon,
    bounds: Bounds,
    size: f32,
    color: Rgba,
) {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "icon sizes are small and scale factors positive"
    )]
    let physical = (size * scene.scale()).ceil() as u32;
    if let Some(mask) = glyphs.icon(icon, physical.max(1)) {
        let at = Bounds::new(
            bounds.x + (bounds.width - size) / 2.0,
            bounds.y + (bounds.height - size) / 2.0,
            size,
            size,
        );
        scene.mask(at, &mask, color);
    } else {
        log::warn!("icon {} does not parse", icon.name());
    }
}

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
    Disclosure<M>,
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
    Motion<M>,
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
        family: thornyui::FontFamily::Sans,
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
