use super::{
    TextAlign, draw_line,
    window_button::{CONTROL_WIDTH, WindowControl, foreground, window_button},
};
use crate::{
    event::Event,
    ui::{Axis, Element, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
    window::drag_event,
};
use thornyui::{
    Bounds, Rgba,
    geometry::coordinate,
    text::{FontWeight, single_line},
    theme::{TEXT_CONTROL, Theme},
};

/// Space between the bar's edge and its first item.
const EDGE: f32 = 12.0;
/// Extra width of the outermost window button's cell, which reaches the bar's edge, that its
/// lit square keeps clear of.
const CONTROLS_EDGE: f32 = 4.0;
/// Space between neighboring leading or trailing items.
const SPACING: f32 = 4.0;
/// Space between the item groups and the title.
const GAP: f32 = 8.0;

/// Which window buttons a [`TitleBar`] shows.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is an independent button"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowControls {
    /// The minimize button.
    pub minimize: bool,
    /// The maximize and restore button, which is hidden while the window cannot be resized.
    pub maximize: bool,
    /// The close button.
    pub close: bool,
    /// Whether the buttons sit at the start edge of the bar instead of the end. The start edge
    /// is the left in left-to-right languages.
    pub at_start: bool,
}

impl WindowControls {
    /// Minimize, maximize and close at the end edge.
    pub const ALL: Self = Self {
        minimize: true,
        maximize: true,
        close: true,
        at_start: false,
    };
    /// Only close, for dialogs.
    pub const CLOSE: Self = Self {
        minimize: false,
        maximize: false,
        close: true,
        at_start: false,
    };
    /// No buttons.
    pub const NONE: Self = Self {
        minimize: false,
        maximize: false,
        close: false,
        at_start: false,
    };

    /// The same buttons at the start edge.
    #[must_use]
    pub const fn at_start(mut self) -> Self {
        self.at_start = true;
        self
    }

    fn controls(self) -> Vec<WindowControl> {
        [
            (self.minimize, WindowControl::Minimize),
            (self.maximize, WindowControl::Maximize),
            (self.close, WindowControl::Close),
        ]
        .into_iter()
        .filter_map(|(shown, control)| shown.then_some(control))
        .collect()
    }
}

impl Default for WindowControls {
    fn default() -> Self {
        Self::ALL
    }
}

/// Where the title sits between the leading and trailing items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TitleAlign {
    /// After the leading items.
    #[default]
    Start,
    /// Centered on the whole bar, moved aside only as far as the items around it need.
    Center,
}

/// The built-in title bar: the window title, optional items before and after it, and window
/// buttons, over a strip that moves the window like a [`drag_area`](super::drag_area).
///
/// The bar is a faint band over the window background with a hairline along its bottom edge.
///
/// Every part can change:
///
/// ```
/// use thornyui_widgets::{Decorations, widgets::{TitleAlign, WindowControls, button, text_input, title_bar}};
///
/// #[derive(Clone)]
/// enum Message { Back, Search(String), Menu }
///
/// let bar = title_bar()
///     .height(44.0)
///     .leading(button("Back").on_press(Message::Back))
///     .center(text_input("Search", "").on_input(Message::Search))
///     .trailing(button("Menu").on_press(Message::Menu))
///     .controls(WindowControls::ALL)
///     .align(TitleAlign::Center);
/// let decorations = Decorations::client(bar);
/// ```
///
/// The bar names its parts for automation: `title-bar.title` for the default title, and
/// `title-bar.minimize`, `title-bar.maximize` and `title-bar.close` for the buttons.
///
/// For a bar that looks nothing like this one, give [`Decorations::client`](crate::Decorations)
/// any element instead and build it from [`drag_area`](super::drag_area) and
/// [`window_button`](super::window_button).
pub struct TitleBar<M> {
    height: Option<f32>,
    title: Option<String>,
    align: TitleAlign,
    leading: Vec<Element<M>>,
    center: Option<Element<M>>,
    trailing: Vec<Element<M>>,
    controls: WindowControls,
    control_width: f32,
    background: Option<Rgba>,
}

/// A title bar showing the window's title with minimize, maximize and close buttons.
pub fn title_bar<M>() -> TitleBar<M> {
    TitleBar {
        height: None,
        title: None,
        align: TitleAlign::Start,
        leading: Vec::new(),
        center: None,
        trailing: Vec::new(),
        controls: WindowControls::ALL,
        control_width: CONTROL_WIDTH,
        background: None,
    }
}

impl<M> TitleBar<M> {
    /// The bar's height in logical pixels. The default is the theme's title bar height, which
    /// grows with the text size.
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = (height.is_finite() && height >= 0.0).then_some(height);
        self
    }

    /// Text to show instead of the window title.
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(single_line(&title.into()));
        self
    }

    /// Where the title sits.
    #[must_use]
    pub const fn align(mut self, align: TitleAlign) -> Self {
        self.align = align;
        self
    }

    /// Adds an item at the start of the bar, after the items added before it.
    #[must_use]
    pub fn leading(mut self, item: impl Into<Element<M>>) -> Self {
        self.leading.push(item.into());
        self
    }

    /// Shows `item` where the title would be, such as a search field or tabs. An item that
    /// stretches horizontally, like a text field, fills the space between the other items.
    #[must_use]
    pub fn center(mut self, item: impl Into<Element<M>>) -> Self {
        self.center = Some(item.into());
        self
    }

    /// Adds an item at the end of the bar, before the window buttons, after the items added
    /// before it.
    #[must_use]
    pub fn trailing(mut self, item: impl Into<Element<M>>) -> Self {
        self.trailing.push(item.into());
        self
    }

    /// Which window buttons to show and where.
    #[must_use]
    pub const fn controls(mut self, controls: WindowControls) -> Self {
        self.controls = controls;
        self
    }

    /// The width of each window button's cell. The default is 36 logical pixels, around a
    /// 32 pixel square that lights up under the pointer.
    #[must_use]
    pub fn control_width(mut self, width: f32) -> Self {
        if width.is_finite() && width >= 0.0 {
            self.control_width = width;
        }
        self
    }

    /// The bar's fill, instead of the theme's title bar fill over the window background.
    #[must_use]
    pub const fn background(mut self, color: Rgba) -> Self {
        self.background = Some(color);
        self
    }
}

impl<M: 'static> From<TitleBar<M>> for Element<M> {
    fn from(bar: TitleBar<M>) -> Self {
        let leading = bar.leading.len();
        let trailing = bar.trailing.len();
        let controls = bar.controls.controls();
        let mut children = bar.leading;
        children.push(bar.center.unwrap_or_else(|| {
            Element::new(WindowTitle {
                title: bar.title,
                align: bar.align,
            })
            .name("title-bar.title")
        }));
        children.extend(bar.trailing);
        let outermost = if bar.controls.at_start {
            0
        } else {
            controls.len().saturating_sub(1)
        };
        children.extend(controls.iter().enumerate().map(|(index, &control)| {
            let mut button = window_button(control);
            if index == outermost {
                button = button.outer_margin(CONTROLS_EDGE, !bar.controls.at_start);
            }
            Element::new(button).name(control.name())
        }));
        Element::new(TitleBarWidget {
            children,
            leading,
            trailing,
            controls,
            controls_at_start: bar.controls.at_start,
            height: bar.height,
            align: bar.align,
            control_width: bar.control_width,
            background: bar.background,
        })
    }
}

/// A [`TitleBar`] once built: its children are the leading items, the title or center item, the
/// trailing items and the window buttons, in that order.
struct TitleBarWidget<M> {
    children: Vec<Element<M>>,
    leading: usize,
    trailing: usize,
    controls: Vec<WindowControl>,
    controls_at_start: bool,
    height: Option<f32>,
    align: TitleAlign,
    control_width: f32,
    background: Option<Rgba>,
}

impl<M> TitleBarWidget<M> {
    fn bar_height(&self, theme: &Theme) -> f32 {
        self.height
            .unwrap_or_else(|| coordinate(theme.title_bar_height()))
    }
}

/// Places an item `size` along a bar at `bounds`, `x` from the start edge, vertically centered,
/// mirroring for right-to-left languages.
fn place(bounds: Bounds, rtl: bool, x: f32, size: Size) -> Bounds {
    let height = size.height.min(bounds.height);
    let y = bounds.y + (bounds.height - height) / 2.0;
    let x = if rtl {
        bounds.right() - (x - bounds.x) - size.width
    } else {
        x
    };
    Bounds::new(x, y, size.width, height)
}

impl<M> Widget<M> for TitleBarWidget<M> {
    fn children(&self) -> &[Element<M>] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.children
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let height = self.bar_height(cx.theme()).min(available.height);
        let width = if available.width.is_finite() {
            available.width
        } else {
            let proposal = Size::new(f32::INFINITY, height);
            let items: f32 = self
                .children
                .iter_mut()
                .map(|child| child.measure(cx, proposal).width + SPACING)
                .sum();
            items + 2.0 * EDGE
        };
        Size::new(width, height)
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "a title bar holds a handful of items"
    )]
    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        let rtl = cx.theme().is_rtl();
        let height = bounds.height;
        let proposal = Size::new(f32::INFINITY, height);
        let resizable = cx.window().resizable;

        let outermost = if self.controls_at_start {
            0
        } else {
            self.controls.len().saturating_sub(1)
        };
        let widths: Vec<f32> = self
            .controls
            .iter()
            .enumerate()
            .map(|(index, &control)| {
                if control == WindowControl::Maximize && !resizable {
                    0.0
                } else if index == outermost {
                    self.control_width + CONTROLS_EDGE
                } else {
                    self.control_width
                }
            })
            .collect();
        let controls_width: f32 = widths.iter().sum();
        let (mut control_x, start, end) = if self.controls_at_start {
            (
                bounds.x,
                bounds.x + controls_width + EDGE,
                bounds.right() - EDGE,
            )
        } else {
            (
                bounds.right() - controls_width,
                bounds.x + EDGE,
                bounds.right() - controls_width - EDGE,
            )
        };
        let first_control = self.children.len() - self.controls.len();
        for (child, width) in self.children[first_control..].iter_mut().zip(widths) {
            let size = Size::new(width, height);
            child.measure(cx, size);
            child.arrange(cx, place(bounds, rtl, control_x, size));
            control_x += width;
        }

        let mut x = start;
        for child in &mut self.children[..self.leading] {
            let size = child.measure(cx, proposal);
            child.arrange(cx, place(bounds, rtl, x, size));
            x += size.width + SPACING;
        }
        let region_start = if self.leading > 0 {
            x - SPACING + GAP
        } else {
            x
        };

        let center = self.leading;
        let trailing = center + 1..center + 1 + self.trailing;
        let sizes: Vec<Size> = self.children[trailing.clone()]
            .iter_mut()
            .map(|child| child.measure(cx, proposal))
            .collect();
        let trailing_width = sizes.iter().map(|size| size.width).sum::<f32>()
            + SPACING * sizes.len().saturating_sub(1) as f32;
        let mut x = end - trailing_width;
        let region_end = if sizes.is_empty() { end } else { x - GAP };
        for (child, size) in self.children[trailing].iter_mut().zip(sizes) {
            child.arrange(cx, place(bounds, rtl, x, size));
            x += size.width + SPACING;
        }

        let region_end = region_end.max(region_start);
        let room = region_end - region_start;
        let child = &mut self.children[center];
        let measured = child.measure(cx, Size::new(room, height));
        let width = if child.flex(Axis::Horizontal) > 0.0 {
            room
        } else {
            measured.width.min(room)
        };
        let x = match self.align {
            TitleAlign::Start => region_start,
            TitleAlign::Center => (bounds.x + (bounds.width - width) / 2.0)
                .min(region_end - width)
                .max(region_start),
        };
        child.arrange(cx, place(bounds, rtl, x, Size::new(width, measured.height)));
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let fill = self.background.unwrap_or(theme.title_bar_fill);
        let bounds = cx.bounds();
        cx.scene().fill(bounds, fill);
        cx.scene().fill(
            Bounds::new(bounds.x, bounds.bottom() - 1.0, bounds.width, 1.0),
            theme.control_border,
        );
        for child in &self.children {
            child.paint(cx);
        }
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        drag_event(cx, event)
    }

    fn flex(&self, axis: Axis) -> f32 {
        match axis {
            Axis::Horizontal => 1.0,
            Axis::Vertical => 0.0,
        }
    }

    fn interactive(&self) -> bool {
        true
    }

    fn retains_focus(&self) -> bool {
        true
    }
}

/// The window title, dimmed while the window is in the background.
struct WindowTitle {
    title: Option<String>,
    align: TitleAlign,
}

impl WindowTitle {
    fn content<'a>(&'a self, window_title: &'a str) -> std::borrow::Cow<'a, str> {
        match &self.title {
            Some(title) => title.as_str().into(),
            None => single_line(window_title).into(),
        }
    }
}

impl<M> Widget<M> for WindowTitle {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let theme = cx.theme();
        let content = self.content(&cx.window().title).into_owned();
        let width = if content.is_empty() {
            0.0
        } else {
            cx.text()
                .measure(&content, theme.text(TEXT_CONTROL), FontWeight::SEMIBOLD)
                .ceil()
        };
        Size::new(
            width.min(available.width),
            coordinate(theme.line_height(TEXT_CONTROL)).min(available.height),
        )
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let window = cx.window();
        let content = self.content(&window.title).into_owned();
        let color = foreground(cx.theme(), window.focused);
        let bounds = cx.bounds();
        let align = match self.align {
            TitleAlign::Start => TextAlign::Start,
            TitleAlign::Center => TextAlign::Center,
        };
        draw_line(
            cx,
            bounds,
            &content,
            TEXT_CONTROL,
            FontWeight::SEMIBOLD,
            color,
            align,
        );
    }
}
