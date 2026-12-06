use super::{TextAlign as LineAlign, draw_line};
use crate::ui::StateView;
use crate::{
    event::{Cursor, Event, PointerButton},
    scroll::selection_fill,
    text_edit::{EditAction, EditState, Selection, handle_key, splice_preedit},
    ui::{Axis, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use thornyui::{
    Affinity, Bounds, FontWeight, TextAlign, TextLayout, TextStyle, TextSystem, TextWrap, Theme,
    controls::{ControlState, flat_control},
    geometry::coordinate,
    theme::{LINE_HEIGHT, TEXT_CONTROL},
};

const PADDING: f32 = 12.0;
const DEFAULT_WIDTH: f32 = 240.0;
const CARET_WIDTH: f32 = 1.0;
const UNDERLINE: f32 = 2.0;

type OnInput<M> = Box<dyn Fn(String) -> M>;

/// A single-line text input box.
///
/// The application owns the text: the field shows `value` and reports each edit through
/// [`on_input`](TextInput::on_input), and the application passes the new value back in its next
/// view. A field without `on_input` is read-only (still selectable and copyable).
///
/// Supports grapheme and word caret movement, Shift/pointer/double-click/triple-click selection,
/// clipboard copy/cut/paste (`Ctrl+C`/`X`/`V`), undo/redo (`Ctrl+Z`/`Shift+Z`/`Y`), `Ctrl+A`
/// select-all, input method preedit, and [`on_submit`](TextInput::on_submit) on Enter.
pub struct TextInput<M> {
    placeholder: String,
    value: String,
    width: Option<f32>,
    on_input: Option<OnInput<M>>,
    on_submit: Option<M>,
}

/// A single-line input box showing `value`, or `placeholder` while it is empty.
pub fn text_input<M>(placeholder: impl Into<String>, value: impl Into<String>) -> TextInput<M> {
    TextInput {
        placeholder: thornyui::text::single_line(&placeholder.into()),
        value: value.into(),
        width: None,
        on_input: None,
        on_submit: None,
    }
}

impl<M: 'static> TextInput<M> {
    /// Makes the field editable; `on_input` turns each edited value into a message.
    #[must_use]
    pub fn on_input(mut self, on_input: impl Fn(String) -> M + 'static) -> Self {
        self.on_input = Some(Box::new(on_input));
        self
    }

    /// The message sent when Enter is pressed in the field.
    #[must_use]
    pub fn on_submit(mut self, message: M) -> Self {
        self.on_submit = Some(message);
        self
    }

    /// Fixes the field's logical width.
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = (width.is_finite() && width >= 0.0).then_some(width);
        self
    }

    fn content_bounds(bounds: Bounds) -> Bounds {
        bounds.inset(PADDING, 0.0)
    }

    fn style(theme: &Theme) -> TextStyle {
        TextStyle {
            size: theme.text(TEXT_CONTROL),
            weight: FontWeight::NORMAL,
            wrap: TextWrap::None,
            align: TextAlign::Start,
            direction: theme.direction,
            max_lines: None,
            line_height: LINE_HEIGHT,
        }
    }

    fn layout_value(
        text: &mut TextSystem,
        theme: &Theme,
        content: &str,
        scale: f32,
    ) -> std::sync::Arc<TextLayout> {
        text.layout_text(content, &Self::style(theme), None, scale)
    }

    fn ensure_caret_visible(
        state: &mut EditState,
        caret_x: f32,
        content_width: f32,
        total_width: f32,
    ) {
        let max_scroll = (total_width + CARET_WIDTH - content_width).max(0.0);
        let mut scroll = state.scroll_x.clamp(0.0, max_scroll);
        if caret_x < scroll {
            scroll = caret_x;
        } else if caret_x + CARET_WIDTH > scroll + content_width {
            scroll = caret_x + CARET_WIDTH - content_width;
        }
        state.scroll_x = scroll.clamp(0.0, max_scroll);
    }

    fn update_scroll(&self, cx: &mut EventCx<'_, M>) {
        let bounds = cx.bounds();
        let content = Self::content_bounds(bounds);
        let theme = cx.theme();
        let scale = cx.scale();
        let layout = Self::layout_value(cx.text(), theme, &self.value, scale);
        let state = cx.state_mut::<EditState>();
        let sel = state.ensure_selection(&self.value, self.value.len());
        let caret = layout.caret_rect(sel.head, sel.affinity);
        Self::ensure_caret_visible(state, caret.x, content.width, layout.width());
    }

    fn emit_edit(&self, cx: &mut EventCx<'_, M>, next: String) -> Status {
        let Some(on_input) = &self.on_input else {
            return Status::Handled;
        };
        cx.emit(on_input(next));
        Status::Handled
    }

    fn handle_key_event(&self, cx: &mut EventCx<'_, M>, key: &crate::event::KeyEvent) -> Status
    where
        M: Clone,
    {
        let now = cx.now();
        let theme = cx.theme();
        let scale = cx.scale();
        let layout = Self::layout_value(cx.text(), theme, &self.value, scale);
        let editable = self.on_input.is_some();
        let action = {
            let state = cx.state_mut::<EditState>();
            handle_key(&self.value, state, &layout, key, editable, false, 1, now)
        };
        match action {
            EditAction::Ignored => Status::Ignored,
            EditAction::Unchanged => Status::Handled,
            EditAction::Moved => {
                self.update_scroll(cx);
                cx.request_paint();
                Status::Handled
            }
            EditAction::Edited(next) => self.emit_edit(cx, next),
            EditAction::Copy(copied) => {
                cx.copy(copied);
                Status::Handled
            }
            EditAction::Cut { value, copied } => {
                cx.copy(copied);
                self.emit_edit(cx, value)
            }
            EditAction::Paste => {
                cx.request_paste();
                Status::Handled
            }
            EditAction::Submit => match &self.on_submit {
                Some(message) => {
                    if !key.repeat {
                        cx.emit(message.clone());
                    }
                    Status::Handled
                }
                None => Status::Ignored,
            },
        }
    }
}

/// How far the text scrolls left so a caret at `caret_x` stays inside `width`.
fn scroll_offset(current: f32, caret_x: f32, width: f32, total_width: f32) -> f32 {
    let max_scroll = (total_width + CARET_WIDTH - width).max(0.0);
    let mut scroll = current.clamp(0.0, max_scroll);
    if caret_x < scroll {
        scroll = caret_x;
    } else if caret_x + CARET_WIDTH > scroll + width {
        scroll = caret_x + CARET_WIDTH - width;
    }
    scroll.clamp(0.0, max_scroll)
}

impl<M: Clone + 'static> Widget<M> for TextInput<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let width = if let Some(w) = self.width {
            w.min(available.width)
        } else if available.width.is_finite() {
            available.width
        } else {
            DEFAULT_WIDTH
        };
        Size::new(width, coordinate(cx.theme().search_height()))
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let bounds = cx.bounds();
        let state = cx.state::<EditState>();
        let sel = state.map_or_else(
            || Selection::caret(self.value.len(), Affinity::After),
            |s| s.selection_for(&self.value, self.value.len()),
        );
        let preedit = state.map_or("", |s| s.preedit.as_str());
        let saved_scroll = state.map_or(0.0, |s| s.scroll_x);
        let focused = cx.has_focus();

        cx.scene().fill(bounds, theme.tile_fill);
        let overlay = ControlState {
            hovered: cx.is_hovered() && !focused,
            selected: false,
            focused: cx.focus_visible(),
        };
        flat_control(cx.scene(), bounds, theme, overlay);
        if focused {
            cx.scene().fill(
                Bounds::new(
                    bounds.x,
                    bounds.bottom() - UNDERLINE,
                    bounds.width,
                    UNDERLINE,
                ),
                theme.accent,
            );
        }

        let content = Self::content_bounds(bounds);
        let size = theme.text(TEXT_CONTROL);
        let line_h = size * LINE_HEIGHT;
        let line_top = content.y + (content.height - line_h) / 2.0;
        let show_caret = focused
            && cx
                .state::<EditState>()
                .is_none_or(|state| state.caret_visible(cx.now(), cx.cursor_blink()));

        if self.value.is_empty() && preedit.is_empty() {
            draw_line(
                cx,
                content,
                &self.placeholder,
                TEXT_CONTROL,
                FontWeight::NORMAL,
                theme.text_secondary,
                LineAlign::Start,
            );
            if show_caret {
                cx.scene().fill(
                    Bounds::new(content.x, line_top, CARET_WIDTH, line_h),
                    theme.text_primary,
                );
            }
            return;
        }

        let scale = cx.scene().scale();
        let (shown, caret_offset, preedit_range) = splice_preedit(&self.value, sel, preedit);
        let layout = Self::layout_value(cx.text(), theme, &shown, scale);
        let caret_rect = layout.caret_rect(caret_offset, sel.affinity);
        let offset = scroll_offset(saved_scroll, caret_rect.x, content.width, layout.width());
        let text_x = content.x - offset;

        cx.scene().push_clip(content);
        if focused && preedit.is_empty() {
            let range = sel.range();
            if !range.is_empty() {
                let fill = selection_fill(theme);
                for rect in layout.selection_rects(range) {
                    cx.scene().fill(
                        Bounds::new(text_x + rect.x, line_top + rect.y, rect.width, rect.height),
                        fill,
                    );
                }
            }
        }

        cx.scene()
            .text_layout(&layout, text_x, line_top, theme.text_primary);

        if let Some(pr) = preedit_range {
            for rect in layout.selection_rects(pr) {
                cx.scene().fill(
                    Bounds::new(
                        text_x + rect.x,
                        line_top + rect.bottom() - 1.0,
                        rect.width,
                        1.0,
                    ),
                    theme.text_primary,
                );
            }
        }

        if show_caret {
            cx.scene().fill(
                Bounds::new(text_x + caret_rect.x, line_top, CARET_WIDTH, line_h),
                theme.text_primary,
            );
        }
        cx.scene().pop_clip();
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let now = cx.now();
        let bounds = cx.bounds();
        let content = Self::content_bounds(bounds);
        let theme = cx.theme();
        let scale = cx.scale();

        match event {
            Event::FocusGained => {
                let state = cx.state_mut::<EditState>();
                state.ensure_selection(&self.value, self.value.len());
                state.reset_blink(now);
                self.update_scroll(cx);
                cx.request_paint();
                Status::Handled
            }
            Event::FocusLost => {
                let state = cx.state_mut::<EditState>();
                state.preedit.clear();
                state.pointer_release();
                cx.clear_ime_cursor();
                cx.request_paint();
                Status::Handled
            }
            Event::PointerPressed {
                x,
                y,
                button: PointerButton::Left,
                clicks,
            } => {
                let layout = Self::layout_value(cx.text(), theme, &self.value, scale);
                let shift = cx.modifiers().shift;
                let scroll_x = cx.state_mut::<EditState>().scroll_x;
                let line_top = content.y + (content.height - layout.line_height()) / 2.0;
                let (offset, affinity) = layout.hit(*x - content.x + scroll_x, *y - line_top);
                let state = cx.state_mut::<EditState>();
                state.pointer_press(&self.value, &layout, offset, affinity, *clicks, shift);
                state.reset_blink(now);
                self.update_scroll(cx);
                cx.request_paint();
                Status::Handled
            }
            Event::PointerMoved { x, y } => {
                if cx.state_mut::<EditState>().dragging.is_none() {
                    return Status::Ignored;
                }
                let layout = Self::layout_value(cx.text(), theme, &self.value, scale);
                let scroll_x = cx.state_mut::<EditState>().scroll_x;
                let line_top = content.y + (content.height - layout.line_height()) / 2.0;
                let (offset, affinity) = layout.hit(*x - content.x + scroll_x, *y - line_top);
                let changed = {
                    let state = cx.state_mut::<EditState>();
                    state.pointer_drag(&self.value, &layout, offset, affinity)
                };
                if changed {
                    cx.state_mut::<EditState>().reset_blink(now);
                    self.update_scroll(cx);
                    cx.request_paint();
                }
                Status::Handled
            }
            Event::PointerPressed { .. }
            | Event::PointerReleased { .. }
            | Event::PointerCancelled => {
                cx.state_mut::<EditState>().pointer_release();
                Status::Handled
            }
            Event::Key(key) if key.pressed => self.handle_key_event(cx, key),
            Event::Text(typed) => {
                if self.on_input.is_none() {
                    return Status::Ignored;
                }
                let clean: String = typed.chars().filter(|c| !c.is_control()).collect();
                let next = cx
                    .state_mut::<EditState>()
                    .insert_text(&self.value, &clean, now, true);
                self.emit_edit(cx, next)
            }
            Event::Paste(pasted) => {
                if self.on_input.is_none() {
                    return Status::Ignored;
                }
                let clean: String = pasted
                    .chars()
                    .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
                    .filter(|c| !c.is_control())
                    .collect();
                let next = cx
                    .state_mut::<EditState>()
                    .insert_text(&self.value, &clean, now, false);
                self.emit_edit(cx, next)
            }
            Event::Preedit(preedit) => {
                let state = cx.state_mut::<EditState>();
                state.preedit.clone_from(preedit);
                state.reset_blink(now);
                cx.request_paint();
                Status::Handled
            }
            _ => Status::Ignored,
        }
    }

    fn flex(&self, axis: Axis) -> f32 {
        match axis {
            Axis::Horizontal => {
                if self.width.is_some() {
                    0.0
                } else {
                    1.0
                }
            }
            Axis::Vertical => 0.0,
        }
    }

    fn interactive(&self) -> bool {
        true
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        true
    }

    fn next_wake(
        &self,
        state: StateView<'_>,
        now: std::time::Instant,
        blink: crate::text_edit::CursorBlink,
    ) -> Option<std::time::Instant> {
        state
            .get::<EditState>()
            .and_then(|s| s.next_blink_at(now, blink))
    }

    fn cursor(&self) -> Cursor {
        Cursor::Text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_edit::{next_grapheme, next_word, previous_grapheme, previous_word};

    #[test]
    fn graphemes_move_as_one() {
        let value = "ae\u{301}b";
        assert_eq!(next_grapheme(value, 1), 4);
        assert_eq!(previous_grapheme(value, 4), 1);
        assert_eq!(previous_grapheme(value, 0), 0);
        assert_eq!(next_grapheme(value, value.len()), value.len());
    }

    #[test]
    fn words_skip_surrounding_spaces() {
        let value = "hello  big world";
        assert_eq!(previous_word(value, value.len()), 11);
        assert_eq!(previous_word(value, 11), 7);
        assert_eq!(previous_word(value, 7), 0);
        assert_eq!(next_word(value, 0), 5);
        assert_eq!(next_word(value, 5), 10);
        assert_eq!(next_word(value, 10), value.len());
    }

    #[test]
    fn the_caret_scrolls_into_view() {
        assert!(scroll_offset(0.0, 50.0, 100.0, 200.0).abs() < f32::EPSILON);
        assert!(
            (scroll_offset(0.0, 150.0, 100.0, 200.0) - (50.0 + CARET_WIDTH)).abs() < f32::EPSILON
        );
    }

    #[test]
    fn carets_inside_characters_snap_back() {
        assert_eq!(Selection::caret(1, Affinity::After).clamped("é").head, 0);
        assert_eq!(Selection::caret(10, Affinity::After).clamped("abc").head, 3);
    }
}
