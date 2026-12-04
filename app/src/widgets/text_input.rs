use super::{TextAlign, draw_line};
use crate::{
    event::{Cursor, Event, Key, PointerButton},
    ui::{Axis, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use thornyui::{
    Bounds, TextSystem,
    controls::{ControlState, flat_control},
    geometry::coordinate,
    text::FontWeight,
    theme::{LINE_HEIGHT, TEXT_CONTROL},
};
use unicode_segmentation::UnicodeSegmentation;

const PADDING: f32 = 12.0;
const DEFAULT_WIDTH: f32 = 240.0;
const CARET_WIDTH: f32 = 1.0;
const UNDERLINE: f32 = 2.0;

type OnInput<M> = Box<dyn Fn(String) -> M>;

/// A single-line text field.
///
/// The application owns the text: the field shows `value` and reports each edit through
/// [`on_input`](TextInput::on_input), and the application passes the new value back in its next
/// view. A field without `on_input` is read-only.
///
/// Keys: arrows, Home and End move the caret, with Control by word; Backspace and Delete erase,
/// with Control by word; Enter sends [`on_submit`](TextInput::on_submit).
pub struct TextInput<M> {
    placeholder: String,
    value: String,
    on_input: Option<OnInput<M>>,
    on_submit: Option<M>,
}

/// A field showing `value`, or `placeholder` while it is empty.
pub fn text_input<M>(placeholder: impl Into<String>, value: impl Into<String>) -> TextInput<M> {
    TextInput {
        placeholder: thornyui::text::single_line(&placeholder.into()),
        value: value.into(),
        on_input: None,
        on_submit: None,
    }
}

impl<M> TextInput<M> {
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
}

/// What the field remembers between rebuilds.
#[derive(Clone, Debug, Default)]
struct EditState {
    /// Byte offset of the caret in the value.
    caret: usize,
    /// The input method's uncommitted text, shown at the caret.
    preedit: String,
}

fn clamp_caret(value: &str, caret: usize) -> usize {
    value.floor_char_boundary(caret)
}

fn previous_boundary(value: &str, caret: usize) -> usize {
    value[..caret]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(index, _)| index)
}

fn next_boundary(value: &str, caret: usize) -> usize {
    value[caret..]
        .graphemes(true)
        .next()
        .map_or(caret, |grapheme| caret + grapheme.len())
}

fn previous_word(value: &str, caret: usize) -> usize {
    let before = value[..caret].trim_end();
    before
        .char_indices()
        .rev()
        .find(|(_, character)| character.is_whitespace())
        .map_or(0, |(index, character)| index + character.len_utf8())
}

fn next_word(value: &str, caret: usize) -> usize {
    let after = &value[caret..];
    let word_start = after.len() - after.trim_start().len();
    after[word_start..]
        .char_indices()
        .find(|(_, character)| character.is_whitespace())
        .map_or(value.len(), |(index, _)| caret + word_start + index)
}

/// How far the text scrolls left so the caret at `caret_x` stays inside `width`.
fn scroll_offset(caret_x: f32, width: f32) -> f32 {
    (caret_x + CARET_WIDTH - width).max(0.0)
}

fn text_width(text: &mut TextSystem, content: &str, size: f32) -> f32 {
    if content.is_empty() {
        0.0
    } else {
        text.measure(content, size, FontWeight::NORMAL)
    }
}

impl<M> TextInput<M> {
    fn content_bounds(bounds: Bounds) -> Bounds {
        bounds.inset(PADDING, 0.0)
    }

    fn edit(&self, cx: &mut EventCx<'_, M>, value: String, caret: usize) -> Status {
        let Some(on_input) = &self.on_input else {
            return Status::Handled;
        };
        cx.state_mut::<EditState>().caret = caret;
        cx.emit(on_input(value));
        Status::Handled
    }

    fn move_caret(cx: &mut EventCx<'_, M>, caret: usize) -> Status {
        cx.state_mut::<EditState>().caret = caret;
        cx.request_paint();
        Status::Handled
    }

    /// The caret position nearest to `x`, with the text scrolled as it was last painted.
    fn caret_at(&self, cx: &mut EventCx<'_, M>, x: f32, caret: usize) -> usize {
        let content = Self::content_bounds(cx.bounds());
        let size = cx.theme().text(TEXT_CONTROL);
        let text = cx.text();
        let offset = scroll_offset(text_width(text, &self.value[..caret], size), content.width);
        let target = x - content.x + offset;
        let mut best = (0, f32::INFINITY);
        let boundaries = self
            .value
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .chain([self.value.len()]);
        for boundary in boundaries {
            let distance = (text_width(text, &self.value[..boundary], size) - target).abs();
            if distance < best.1 {
                best = (boundary, distance);
            }
        }
        best.0
    }

    fn key(&self, cx: &mut EventCx<'_, M>, key: &crate::event::KeyEvent, caret: usize) -> Status
    where
        M: Clone,
    {
        let value = &self.value;
        let by_word = key.modifiers.control;
        match key.key {
            Key::Backspace if caret > 0 => {
                let start = if by_word {
                    previous_word(value, caret)
                } else {
                    previous_boundary(value, caret)
                };
                self.edit(cx, format!("{}{}", &value[..start], &value[caret..]), start)
            }
            Key::Delete if caret < value.len() => {
                let end = if by_word {
                    next_word(value, caret)
                } else {
                    next_boundary(value, caret)
                };
                self.edit(cx, format!("{}{}", &value[..caret], &value[end..]), caret)
            }
            Key::Backspace | Key::Delete => Status::Handled,
            Key::ArrowLeft => Self::move_caret(
                cx,
                if by_word {
                    previous_word(value, caret)
                } else {
                    previous_boundary(value, caret)
                },
            ),
            Key::ArrowRight => Self::move_caret(
                cx,
                if by_word {
                    next_word(value, caret)
                } else {
                    next_boundary(value, caret)
                },
            ),
            Key::Home => Self::move_caret(cx, 0),
            Key::End => Self::move_caret(cx, value.len()),
            Key::Enter => match &self.on_submit {
                Some(message) => {
                    cx.emit(message.clone());
                    Status::Handled
                }
                None => Status::Ignored,
            },
            _ => Status::Ignored,
        }
    }
}

impl<M: Clone> Widget<M> for TextInput<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let width = if available.width.is_finite() {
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
        let caret = clamp_caret(
            &self.value,
            state.map_or(self.value.len(), |state| state.caret),
        );
        let preedit = state.map_or("", |state| state.preedit.as_str());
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
        let line_top = content.y + (content.height - size * LINE_HEIGHT) / 2.0;
        if self.value.is_empty() && preedit.is_empty() {
            draw_line(
                cx,
                content,
                &self.placeholder,
                TEXT_CONTROL,
                FontWeight::NORMAL,
                theme.text_secondary,
                TextAlign::Start,
            );
            if focused {
                cx.scene().fill(
                    Bounds::new(content.x, line_top, CARET_WIDTH, size * LINE_HEIGHT),
                    theme.text_primary,
                );
            }
            return;
        }

        let before = &self.value[..caret];
        let shown = format!("{before}{preedit}{}", &self.value[caret..]);
        let (scene, text) = cx.scene_and_text();
        let preedit_start = text_width(text, before, size);
        let caret_x = text_width(text, &format!("{before}{preedit}"), size);
        let offset = scroll_offset(caret_x, content.width);
        let shaped = text.shape(&shown, size, FontWeight::NORMAL, scene.scale());
        scene.push_clip(content);
        scene.text(&shaped, content.x - offset, line_top, theme.text_primary);
        if !preedit.is_empty() {
            scene.fill(
                Bounds::new(
                    content.x - offset + preedit_start,
                    line_top + size * LINE_HEIGHT - 1.0,
                    caret_x - preedit_start,
                    1.0,
                ),
                theme.text_primary,
            );
        }
        if focused {
            scene.fill(
                Bounds::new(
                    content.x - offset + caret_x,
                    line_top,
                    CARET_WIDTH,
                    size * LINE_HEIGHT,
                ),
                theme.text_primary,
            );
        }
        scene.pop_clip();
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let stored = cx.state_mut::<EditState>().caret;
        let caret = clamp_caret(&self.value, stored);
        match event {
            Event::FocusGained => Self::move_caret(cx, self.value.len()),
            Event::FocusLost => {
                cx.state_mut::<EditState>().preedit.clear();
                cx.request_paint();
                Status::Handled
            }
            Event::PointerPressed {
                x,
                button: PointerButton::Left,
                ..
            } => {
                let caret = self.caret_at(cx, *x, caret);
                Self::move_caret(cx, caret)
            }
            Event::PointerPressed { .. } | Event::PointerReleased { .. } => Status::Handled,
            Event::Key(key) if key.pressed => self.key(cx, key, caret),
            Event::Text(typed) => {
                if self.on_input.is_none() {
                    return Status::Ignored;
                }
                let typed: String = typed.chars().filter(|c| !c.is_control()).collect();
                cx.state_mut::<EditState>().preedit.clear();
                let value = format!("{}{typed}{}", &self.value[..caret], &self.value[caret..]);
                self.edit(cx, value, caret + typed.len())
            }
            Event::Preedit(preedit) => {
                cx.state_mut::<EditState>().preedit.clone_from(preedit);
                cx.request_paint();
                Status::Handled
            }
            _ => Status::Ignored,
        }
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

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        true
    }

    fn cursor(&self) -> Cursor {
        Cursor::Text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphemes_move_as_one() {
        let value = "ae\u{301}b";
        assert_eq!(next_boundary(value, 1), 4);
        assert_eq!(previous_boundary(value, 4), 1);
        assert_eq!(previous_boundary(value, 0), 0);
        assert_eq!(next_boundary(value, value.len()), value.len());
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
        assert!(scroll_offset(50.0, 100.0).abs() < f32::EPSILON);
        assert!((scroll_offset(150.0, 100.0) - (50.0 + CARET_WIDTH)).abs() < f32::EPSILON);
    }

    #[test]
    fn carets_inside_characters_snap_back() {
        assert_eq!(clamp_caret("é", 1), 0);
        assert_eq!(clamp_caret("abc", 10), 3);
    }
}
