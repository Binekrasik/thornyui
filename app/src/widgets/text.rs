use super::{TextAlign, draw_line};
use crate::ui::{LayoutCx, PaintCx, Size, Widget};
use thornyui::{
    Rgba,
    geometry::coordinate,
    text::{FontWeight, single_line},
    theme::TEXT_CONTROL,
};

/// One line of text. Text wider than its space ends in an ellipsis.
#[derive(Clone, Debug)]
pub struct Text {
    content: String,
    size: f32,
    weight: FontWeight,
    color: Option<Rgba>,
}

/// A line of text at the control size in the primary text color.
///
/// Control characters are removed, since a line cannot break.
pub fn text(content: impl Into<String>) -> Text {
    Text {
        content: single_line(&content.into()),
        size: TEXT_CONTROL,
        weight: FontWeight::NORMAL,
        color: None,
    }
}

impl Text {
    /// The type size in logical pixels before the text size preference applies.
    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// The font weight.
    #[must_use]
    pub const fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }

    /// The color, instead of the theme's primary text color.
    #[must_use]
    pub const fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }
}

impl<M> Widget<M> for Text {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let theme = cx.theme();
        let width = cx
            .text()
            .measure(&self.content, theme.text(self.size), self.weight)
            .ceil();
        Size::new(
            width.min(available.width),
            coordinate(theme.line_height(self.size)),
        )
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let color = self.color.unwrap_or(cx.theme().text_primary);
        let bounds = cx.bounds();
        draw_line(
            cx,
            bounds,
            &self.content,
            self.size,
            self.weight,
            color,
            TextAlign::Start,
        );
    }
}
