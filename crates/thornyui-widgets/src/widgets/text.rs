use crate::{
    event::{Cursor, Event, PointerButton},
    scroll::selection_fill,
    text_edit::{EditAction, EditState, handle_key},
    ui::{EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use std::borrow::Cow;
use thornyui::{
    Bounds, FontWeight, Rgba, TextAlign, TextLayout, TextStyle, TextSystem, TextWrap, Theme,
    geometry::coordinate,
    text::single_line,
    theme::{LINE_HEIGHT, TEXT_CONTROL, TEXT_TITLE_1, TEXT_TITLE_2, TEXT_TITLE_3},
};

/// Single-line or multi-line text label.
///
/// By default, [`text`] creates a single-line label whose overflow ends in an ellipsis, and text
/// selection is **off**. Call [`multiline`](Text::multiline) (or construct with
/// [`multiline_text`]) for wrapped multi-line labels, and call [`selectable`](Text::selectable)
/// with `true` when the application wants the user to select and copy the text.
#[derive(Clone, Debug)]
pub struct Text {
    content: String,
    size: f32,
    weight: FontWeight,
    color: Option<Rgba>,
    muted: bool,
    multiline: bool,
    wrap: TextWrap,
    align: TextAlign,
    max_lines: Option<usize>,
    selectable: bool,
}

/// A single-line text label at the control size and medium weight in the primary text color.
///
/// Text selection is off by default; enable it with [`Text::selectable`]. Call
/// [`Text::multiline`] to allow line breaks and wrapping.
pub fn text(content: impl Into<String>) -> Text {
    Text {
        content: content.into(),
        size: TEXT_CONTROL,
        weight: FontWeight::MEDIUM,
        color: None,
        muted: false,
        multiline: false,
        wrap: TextWrap::None,
        align: TextAlign::Start,
        max_lines: Some(1),
        selectable: false,
    }
}

/// A semibold heading at `level`: 1 for the title of a view (27 logical pixels), 2 for a
/// section (23) and 3 for a subsection or a dialog's title (19). Levels past 3 stay at 3.
pub fn heading(level: u8, content: impl Into<String>) -> Text {
    let size = match level {
        0 | 1 => TEXT_TITLE_1,
        2 => TEXT_TITLE_2,
        _ => TEXT_TITLE_3,
    };
    text(content).size(size).weight(FontWeight::SEMIBOLD)
}

/// A multi-line wrapping text label at the control size in the primary text color.
///
/// Preserves explicit newlines, wraps to the available width and keeps text selection off by
/// default until [`Text::selectable`] is enabled.
pub fn multiline_text(content: impl Into<String>) -> Text {
    text(content).multiline()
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

    /// Draws the text in the theme's muted color, for hints and secondary details.
    #[must_use]
    pub const fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// Enables multi-line rendering with word wrapping and preserves newlines.
    #[must_use]
    pub const fn multiline(mut self) -> Self {
        self.multiline = true;
        self.wrap = TextWrap::WordOrGlyph;
        self.max_lines = None;
        self
    }

    /// Sets the wrapping behavior (implicitly enables multi-line mode when not [`TextWrap::None`]).
    #[must_use]
    pub const fn wrap(mut self, wrap: TextWrap) -> Self {
        self.wrap = wrap;
        if !matches!(wrap, TextWrap::None) {
            self.multiline = true;
            if matches!(self.max_lines, Some(1)) {
                self.max_lines = None;
            }
        }
        self
    }

    /// Horizontal text alignment within the label's bounds.
    #[must_use]
    pub const fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// Limits the label to at most `lines` visual lines, adding an ellipsis on overflow.
    #[must_use]
    pub const fn max_lines(mut self, lines: usize) -> Self {
        self.max_lines = Some(lines);
        self
    }

    /// Enables or disables user text selection and copying. Off by default.
    #[must_use]
    pub const fn selectable(mut self, selectable: bool) -> Self {
        self.selectable = selectable;
        self
    }

    fn effective_content(&self) -> Cow<'_, str> {
        if self.multiline {
            Cow::Borrowed(&self.content)
        } else {
            Cow::Owned(single_line(&self.content))
        }
    }

    fn style(&self, theme: &Theme) -> TextStyle {
        TextStyle {
            size: theme.text(self.size),
            weight: self.weight,
            family: thornyui::FontFamily::Sans,
            wrap: if self.multiline {
                self.wrap
            } else {
                TextWrap::None
            },
            align: self.align,
            direction: theme.direction,
            max_lines: if self.multiline {
                self.max_lines
            } else {
                Some(1)
            },
            line_height: LINE_HEIGHT,
        }
    }

    fn layout_for(
        &self,
        text: &mut TextSystem,
        theme: &Theme,
        width: Option<f32>,
        scale: f32,
    ) -> std::sync::Arc<TextLayout> {
        let content = self.effective_content();
        let style = self.style(theme);
        text.layout_text(&content, &style, width, scale)
    }

    fn origin_y(&self, bounds: Bounds, layout: &TextLayout) -> f32 {
        if self.multiline {
            bounds.y
        } else {
            bounds.y + (bounds.height - layout.line_height()) / 2.0
        }
    }
}

impl<M> Widget<M> for Text {
    /// Text gives up width when its stack is too narrow: single lines end in an ellipsis and
    /// multiple lines wrap.
    fn shrink(&self, axis: crate::ui::Axis) -> f32 {
        match axis {
            crate::ui::Axis::Horizontal => 1.0,
            crate::ui::Axis::Vertical => 0.0,
        }
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let theme = cx.theme();
        let scale = cx.scale();
        if !self.multiline {
            let content = self.effective_content();
            let width = cx
                .text()
                .measure(&content, theme.text(self.size), self.weight)
                .ceil();
            return Size::new(
                width.min(available.width),
                coordinate(theme.line_height(self.size)),
            );
        }
        let max_width = available.width.is_finite().then_some(available.width);
        let layout = self.layout_for(cx.text(), theme, max_width, scale);
        let width = if available.width.is_finite() {
            layout.width().ceil().min(available.width)
        } else {
            layout.width().ceil()
        };
        let height = layout
            .height()
            .ceil()
            .max(coordinate(theme.line_height(self.size)))
            .min(available.height);
        Size::new(width, height)
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let color = self.color.unwrap_or(if self.muted {
            theme.text_muted
        } else {
            theme.text_primary
        });
        let bounds = cx.bounds();
        let scale = cx.scene().scale();
        let style = self.style(theme);
        let content = self.effective_content();
        if content.is_empty() {
            return;
        }
        let layout = cx
            .text()
            .layout_text(&content, &style, Some(bounds.width), scale);
        let origin_y = self.origin_y(bounds, &layout);

        cx.scene().push_clip(bounds);
        if self.selectable
            && cx.has_focus()
            && let Some(state) = cx.state::<EditState>()
        {
            let sel = state.selection_for(&content, 0);
            let range = sel.range();
            if !range.is_empty() {
                let fill = selection_fill(theme);
                for rect in layout.selection_rects(range) {
                    // Lines can be a fractional number of pixels tall; whole pixels keep
                    // the translucent fill from doubling up where two lines meet.
                    let rect = Bounds::new(
                        bounds.x + rect.x,
                        origin_y + rect.y,
                        rect.width,
                        rect.height,
                    );
                    let scale = cx.scene().scale();
                    cx.scene().fill(rect.snapped(scale), fill);
                }
            }
        }
        cx.scene().text_layout(&layout, bounds.x, origin_y, color);
        cx.scene().pop_clip();
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        if !self.selectable {
            return Status::Ignored;
        }
        let bounds = cx.bounds();
        let theme = cx.theme();
        let scale = cx.scale();
        let now = cx.now();
        let content = self.effective_content().into_owned();
        let style = self.style(theme);

        match event {
            Event::PointerPressed {
                x,
                y,
                button: PointerButton::Left,
                clicks,
            } => {
                let layout = cx
                    .text()
                    .layout_text(&content, &style, Some(bounds.width), scale);
                let origin_y = self.origin_y(bounds, &layout);
                let (offset, affinity) = layout.hit(*x - bounds.x, *y - origin_y);
                let shift = cx.modifiers().shift;
                cx.state_mut::<EditState>()
                    .pointer_press(&content, &layout, offset, affinity, *clicks, shift);
                cx.request_paint();
                Status::Handled
            }
            Event::PointerMoved { x, y } => {
                if cx.state_mut::<EditState>().dragging.is_none() {
                    return Status::Ignored;
                }
                let layout = cx
                    .text()
                    .layout_text(&content, &style, Some(bounds.width), scale);
                let origin_y = self.origin_y(bounds, &layout);
                let (offset, affinity) = layout.hit(*x - bounds.x, *y - origin_y);
                if cx
                    .state_mut::<EditState>()
                    .pointer_drag(&content, &layout, offset, affinity)
                {
                    cx.request_paint();
                }
                Status::Handled
            }
            Event::PointerReleased { .. } | Event::PointerCancelled => {
                cx.state_mut::<EditState>().pointer_release();
                Status::Handled
            }
            Event::FocusLost => {
                let state = cx.state_mut::<EditState>();
                state.pointer_release();
                state.selection = crate::text_edit::Selection::default();
                cx.request_paint();
                Status::Handled
            }
            Event::Key(key) if key.pressed => {
                let layout = cx
                    .text()
                    .layout_text(&content, &style, Some(bounds.width), scale);
                let action = {
                    let state = cx.state_mut::<EditState>();
                    handle_key(&content, state, &layout, key, false, self.multiline, 1, now)
                };
                match action {
                    EditAction::Moved => {
                        cx.request_paint();
                        Status::Handled
                    }
                    EditAction::Copy(copied) => {
                        cx.copy(copied);
                        Status::Handled
                    }
                    EditAction::Unchanged => Status::Handled,
                    EditAction::Ignored
                    | EditAction::Edited(_)
                    | EditAction::Cut { .. }
                    | EditAction::Paste
                    | EditAction::Submit => Status::Ignored,
                }
            }
            _ => Status::Ignored,
        }
    }

    fn interactive(&self) -> bool {
        self.selectable
    }

    fn focusable(&self) -> bool {
        self.selectable
    }

    fn tab_stop(&self) -> bool {
        false
    }

    fn cursor(&self) -> Cursor {
        if self.selectable {
            Cursor::Text
        } else {
            Cursor::Default
        }
    }
}
