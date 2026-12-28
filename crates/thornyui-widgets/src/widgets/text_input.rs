use super::{FOCUS_FADE, HOVER_FADE, TextAlign as LineAlign, draw_line, faded, levels};
use crate::ui::StateView;
use crate::{
    event::{Cursor, Event, KeyEvent, PointerButton},
    scroll::selection_fill,
    text_edit::{EditAction, EditState, Selection, handle_key, splice_preedit},
    ui::{Axis, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use std::{rc::Rc, sync::Arc};
use thornyui::{
    Affinity, Bounds, FontWeight, Glyph, Quad, TextAlign, TextLayout, TextStyle, TextSystem,
    TextWrap, Theme,
    anim::lerp,
    controls::{self, field_surface},
    geometry::{coordinate, whole_pixels},
    theme::{CONTROL_RADIUS, LINE_HEIGHT, TEXT_CONTROL},
};
use unicode_segmentation::UnicodeSegmentation;

const PADDING: f32 = 15.0;
const DEFAULT_WIDTH: f32 = 240.0;
const CARET_WIDTH: f32 = 1.0;
/// The side of a password field's reveal button.
const EYE: f32 = 20.0;
/// Space between the text and a password field's reveal button.
const EYE_GAP: f32 = 10.0;
/// How far past the reveal button's icon a press still reaches it.
const EYE_REACH: f32 = 6.0;
/// The diameter of a hidden character's dot, as a fraction of the text size.
const DOT: f32 = 0.8;
/// The distance from one hidden character's dot to the next, as a fraction of the text size.
const DOT_ADVANCE: f32 = 0.9;

type OnInput<M> = Box<dyn Fn(String) -> M>;
type OnReveal<M> = Rc<dyn Fn(bool) -> M>;

/// Whether a password field shows its text, kept across rebuilds while the field reveals it on
/// its own.
#[derive(Default)]
struct Reveal {
    shown: bool,
    /// Whether the pointer is over the reveal button.
    hovered: bool,
}

/// A single-line text input box.
///
/// The application owns the text: the field shows `value` and reports each edit through
/// [`on_input`](TextInput::on_input), and the application passes the new value back in its next
/// view. A field without `on_input` is read-only (still selectable and copyable).
///
/// Supports grapheme and word caret movement, Shift/pointer/double-click/triple-click selection,
/// clipboard copy/cut/paste (`Ctrl+C`/`X`/`V`), undo/redo (`Ctrl+Z`/`Shift+Z`/`Y`), `Ctrl+A`
/// select-all, input method preedit, and [`on_submit`](TextInput::on_submit) on Enter.
///
/// Focus turns the field's edge to the focus color.
/// [`password`](TextInput::password) hides the text behind dots.
pub struct TextInput<M> {
    placeholder: String,
    value: String,
    width: Option<f32>,
    password: bool,
    revealed: bool,
    on_reveal: Option<OnReveal<M>>,
    on_input: Option<OnInput<M>>,
    on_submit: Option<M>,
}

/// A single-line input box showing `value`, or `placeholder` while it is empty.
pub fn text_input<M>(placeholder: impl Into<String>, value: impl Into<String>) -> TextInput<M> {
    TextInput {
        placeholder: thornyui::text::single_line(&placeholder.into()),
        value: value.into(),
        width: None,
        password: false,
        revealed: false,
        on_reveal: None,
        on_input: None,
        on_submit: None,
    }
}

/// What a field shows of its text: the text itself, or a dot per character while it is hidden.
enum Shown {
    Text(Arc<TextLayout>),
    Dots(Dots),
}

/// The geometry of hidden text: one dot per grapheme cluster, evenly spaced.
#[derive(Debug)]
struct Dots {
    /// The byte offset where each grapheme cluster starts, then the text's length.
    stops: Vec<usize>,
    advance: f32,
    diameter: f32,
    line_height: f32,
}

impl Dots {
    fn new(value: &str, size: f32, scale: f32) -> Self {
        let stops = value
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .chain(std::iter::once(value.len()))
            .collect();
        Self {
            stops,
            // Whole physical pixels, so every dot is the same distance from the last.
            advance: whole_pixels((size * DOT_ADVANCE).round(), scale),
            diameter: whole_pixels((size * DOT).round(), scale),
            line_height: size * LINE_HEIGHT,
        }
    }

    fn count(&self) -> usize {
        self.stops.len() - 1
    }

    /// How many dots come before `offset`.
    fn index(&self, offset: usize) -> usize {
        self.stops
            .partition_point(|&stop| stop < offset)
            .min(self.count())
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "a field holds far fewer than 2^24 characters"
    )]
    fn x(&self, offset: usize) -> f32 {
        self.index(offset) as f32 * self.advance
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the index is rounded and clamped to the dot count first"
    )]
    fn hit(&self, x: f32) -> usize {
        let index = (x / self.advance).round().clamp(0.0, self.count() as f32) as usize;
        self.stops[index]
    }

    fn width(&self) -> f32 {
        self.x(usize::MAX)
    }
}

impl Shown {
    fn width(&self) -> f32 {
        match self {
            Self::Text(layout) => layout.width(),
            Self::Dots(dots) => dots.width(),
        }
    }

    fn line_height(&self) -> f32 {
        match self {
            Self::Text(layout) => layout.line_height(),
            Self::Dots(dots) => dots.line_height,
        }
    }

    fn caret_x(&self, offset: usize, affinity: Affinity) -> f32 {
        match self {
            Self::Text(layout) => layout.caret_rect(offset, affinity).x,
            Self::Dots(dots) => dots.x(offset),
        }
    }

    fn hit(&self, x: f32, y: f32) -> (usize, Affinity) {
        match self {
            Self::Text(layout) => layout.hit(x, y),
            Self::Dots(dots) => (dots.hit(x), Affinity::After),
        }
    }

    /// Draws the text, or its dots, in `color` with the line's top-left corner at `(x, y)`.
    fn paint(&self, scene: &mut thornyui::Scene, x: f32, y: f32, color: thornyui::Rgba) {
        match self {
            Self::Text(layout) => scene.text_layout(layout, x, y, color),
            Self::Dots(dots) => {
                let top = y + (dots.line_height - dots.diameter) / 2.0;
                let inset = (dots.advance - dots.diameter) / 2.0;
                for &stop in &dots.stops[..dots.count()] {
                    let left = x + dots.x(stop) + inset;
                    scene.quad(
                        Quad::filled(Bounds::new(left, top, dots.diameter, dots.diameter), color)
                            .rounded(dots.diameter / 2.0),
                    );
                }
            }
        }
    }

    /// The boxes that cover `range`, relative to the start of the line.
    fn selection(&self, range: std::ops::Range<usize>) -> Vec<Bounds> {
        match self {
            Self::Text(layout) => layout.selection_rects(range),
            Self::Dots(dots) => {
                let (start, end) = (dots.x(range.start), dots.x(range.end));
                if end > start {
                    vec![Bounds::new(start, 0.0, end - start, dots.line_height)]
                } else {
                    Vec::new()
                }
            }
        }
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

    /// Hides the text behind a dot per character, for passwords, with an eye button at the end
    /// that shows it until pressed again. Hidden text cannot be copied or cut, and counts as
    /// one word.
    #[must_use]
    pub const fn password(mut self) -> Self {
        self.password = true;
        self
    }

    /// Lets the application decide whether a [`password`](Self::password) field shows its
    /// text: the field shows it while `revealed`, and the eye button sends `on_reveal` with the
    /// state the user asks for instead of switching on its own.
    #[must_use]
    pub fn on_reveal(mut self, revealed: bool, on_reveal: impl Fn(bool) -> M + 'static) -> Self {
        self.revealed = revealed;
        self.on_reveal = Some(Rc::new(on_reveal));
        self
    }

    /// Whether the text shows, by the application's choice or the field's own.
    fn revealed(&self, state: Option<&Reveal>) -> bool {
        if self.on_reveal.is_some() {
            self.revealed
        } else {
            state.is_some_and(|reveal| reveal.shown)
        }
    }

    /// Whether the text is hidden at the moment.
    fn hidden(&self, state: Option<&Reveal>) -> bool {
        self.password && !self.revealed(state)
    }

    /// Where the reveal button's icon sits in a field at `bounds`.
    fn eye_bounds(bounds: Bounds, rtl: bool) -> Bounds {
        let x = if rtl {
            bounds.x + PADDING
        } else {
            bounds.right() - PADDING - EYE
        };
        Bounds::new(x, bounds.y + (bounds.height - EYE) / 2.0, EYE, EYE)
    }

    /// Whether `(x, y)` reaches the reveal button.
    fn over_eye(&self, bounds: Bounds, rtl: bool, x: f32, y: f32) -> bool {
        self.password
            && Self::eye_bounds(bounds, rtl)
                .inset(-EYE_REACH, -EYE_REACH)
                .contains(x, y)
    }

    /// Where the text is cut off, with that area's corner radius: at the field's edge, so text
    /// scrolls through the padding, or where a password field's eye begins.
    fn text_clip(
        &self,
        scene: &thornyui::Scene,
        bounds: Bounds,
        content: Bounds,
        rtl: bool,
    ) -> (Bounds, f32) {
        let (interior, radius) =
            controls::field_interior(scene, bounds, coordinate(CONTROL_RADIUS));
        let (left, right) = match (self.password, rtl) {
            (true, false) => (interior.x, content.right()),
            (true, true) => (content.x, interior.right()),
            (false, _) => (interior.x, interior.right()),
        };
        (
            Bounds::new(left, interior.y, right - left, interior.height),
            radius,
        )
    }

    fn content_bounds(&self, bounds: Bounds, rtl: bool) -> Bounds {
        let inner = bounds.inset(PADDING, 0.0);
        if !self.password {
            return inner;
        }
        let width = (inner.width - EYE - EYE_GAP).max(0.0);
        if rtl {
            Bounds::new(inner.right() - width, inner.y, width, inner.height)
        } else {
            Bounds::new(inner.x, inner.y, width, inner.height)
        }
    }

    fn style(theme: &Theme) -> TextStyle {
        TextStyle {
            size: theme.text(TEXT_CONTROL),
            weight: FontWeight::MEDIUM,
            family: thornyui::FontFamily::Sans,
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
    ) -> Arc<TextLayout> {
        text.layout_text(content, &Self::style(theme), None, scale)
    }

    /// How `content` shows: as text, or as dots while `hidden`.
    fn shown(
        text: &mut TextSystem,
        theme: &Theme,
        content: &str,
        scale: f32,
        hidden: bool,
    ) -> Shown {
        if hidden {
            Shown::Dots(Dots::new(content, theme.text(TEXT_CONTROL), scale))
        } else {
            Shown::Text(Self::layout_value(text, theme, content, scale))
        }
    }

    fn update_scroll(&self, cx: &mut EventCx<'_, M>) {
        let bounds = cx.bounds();
        let theme = cx.theme();
        let content = self.content_bounds(bounds, theme.is_rtl());
        let scale = cx.scale();
        let hidden = self.hidden(cx.state::<Reveal>());
        let shown = Self::shown(cx.text(), theme, &self.value, scale, hidden);
        let state = cx.state_mut::<EditState>();
        let sel = state.ensure_selection(&self.value, self.value.len());
        let caret = shown.caret_x(sel.head, sel.affinity);
        state.scroll_x = scroll_offset(state.scroll_x, caret, content.width, shown.width());
    }

    fn emit_edit(&self, cx: &mut EventCx<'_, M>, next: String) -> Status {
        let Some(on_input) = &self.on_input else {
            return Status::Handled;
        };
        cx.emit(on_input(next));
        Status::Handled
    }

    fn handle_key_event(&self, cx: &mut EventCx<'_, M>, key: &KeyEvent) -> Status
    where
        M: Clone,
    {
        let now = cx.now();
        let theme = cx.theme();
        let scale = cx.scale();
        let hidden = self.hidden(cx.state::<Reveal>());
        // Editing only asks the layout where the line starts and ends, which hidden text
        // shares with its dots.
        let layout = Self::layout_value(cx.text(), theme, &self.value, scale);
        let editable = self.on_input.is_some();
        let action = {
            let state = cx.state_mut::<EditState>();
            state.secret = hidden;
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
            EditAction::Copy(_) | EditAction::Cut { .. } if hidden => Status::Handled,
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

    /// The text offset under `(x, y)` in a field at `bounds`.
    fn hit(&self, cx: &mut EventCx<'_, M>, x: f32, y: f32) -> (usize, Affinity, Shown) {
        let bounds = cx.bounds();
        let theme = cx.theme();
        let scale = cx.scale();
        let content = self.content_bounds(bounds, theme.is_rtl());
        let hidden = self.hidden(cx.state::<Reveal>());
        let shown = Self::shown(cx.text(), theme, &self.value, scale, hidden);
        let scroll_x = cx.state_mut::<EditState>().scroll_x;
        let line_top = content.y + (content.height - shown.line_height()) / 2.0;
        let (offset, affinity) = shown.hit(x - content.x + scroll_x, y - line_top);
        cx.state_mut::<EditState>().secret = hidden;
        (offset, affinity, shown)
    }

    /// Paints the reveal button, cross-fading between its eyes.
    fn paint_eye(&self, cx: &mut PaintCx<'_>, bounds: Bounds) {
        let theme = cx.theme();
        let state = cx.state::<Reveal>();
        let shown = self.revealed(state);
        let hovered = state.is_some_and(|reveal| reveal.hovered) && cx.is_hovered();
        let reveal = cx.animate("reveal", f32::from(u8::from(shown)), &FOCUS_FADE);
        let lit = cx.animate("eye", f32::from(u8::from(hovered)), &HOVER_FADE);
        let color = lerp(theme.text_muted, theme.text_primary, lit * 0.7);
        let eye = Self::eye_bounds(bounds, theme.is_rtl());
        let (scene, glyphs) = cx.scene_and_glyphs();
        for (glyph, weight) in [(Glyph::Eye, 1.0 - reveal), (Glyph::EyeOff, reveal)] {
            if weight > 0.0 {
                controls::glyph(scene, glyphs, glyph, eye, 20, faded(color, weight));
            }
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
        Size::new(width, coordinate(cx.theme().field_height()))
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
        let hidden = self.hidden(cx.state::<Reveal>());

        let levels = levels(cx);
        let edge = cx.animate("focus", f32::from(u8::from(focused)), &FOCUS_FADE);
        field_surface(
            cx.scene(),
            bounds,
            theme,
            coordinate(CONTROL_RADIUS),
            levels,
            edge,
        );
        if self.password {
            self.paint_eye(cx, bounds);
        }

        let content = self.content_bounds(bounds, theme.is_rtl());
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
                FontWeight::MEDIUM,
                theme.text_muted,
                LineAlign::Start,
            );
            if show_caret {
                let x = if theme.is_rtl() {
                    content.right() - CARET_WIDTH
                } else {
                    content.x
                };
                cx.scene().fill(
                    Bounds::new(x, line_top, CARET_WIDTH, line_h),
                    theme.text_primary,
                );
            }
            return;
        }

        let scale = cx.scene().scale();
        let (spliced, caret_offset, preedit_range) = splice_preedit(&self.value, sel, preedit);
        let shown = Self::shown(cx.text(), theme, &spliced, scale, hidden);
        let caret_x = shown.caret_x(caret_offset, sel.affinity);
        let offset = scroll_offset(saved_scroll, caret_x, content.width, shown.width());
        let text_x = content.x - offset;

        let (clip, radius) = self.text_clip(cx.scene(), bounds, content, theme.is_rtl());
        cx.scene().push_rounded_clip(clip, radius);
        if focused && preedit.is_empty() {
            let range = sel.range();
            if !range.is_empty() {
                let fill = selection_fill(theme);
                for rect in shown.selection(range) {
                    cx.scene().fill(
                        Bounds::new(text_x + rect.x, line_top + rect.y, rect.width, rect.height),
                        fill,
                    );
                }
            }
        }

        shown.paint(cx.scene(), text_x, line_top, theme.text_primary);

        if let Some(pr) = preedit_range {
            for rect in shown.selection(pr) {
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
                Bounds::new(text_x + caret_x, line_top, CARET_WIDTH, line_h),
                theme.text_primary,
            );
        }
        cx.scene().pop_clip();
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one match over the events a text field handles"
    )]
    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let now = cx.now();
        let bounds = cx.bounds();
        let rtl = cx.theme().is_rtl();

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
                ..
            } if self.over_eye(bounds, rtl, *x, *y) => {
                if let Some(on_reveal) = &self.on_reveal {
                    cx.emit(on_reveal(!self.revealed));
                } else {
                    let reveal = cx.state_mut::<Reveal>();
                    reveal.shown = !reveal.shown;
                }
                cx.request_focus();
                self.update_scroll(cx);
                cx.request_paint();
                Status::Handled
            }
            Event::PointerPressed {
                x,
                y,
                button: PointerButton::Left,
                clicks,
            } => {
                let shift = cx.modifiers().shift;
                let (offset, affinity, _) = self.hit(cx, *x, *y);
                // Clicks only ask the layout where the paragraph starts and ends, which hidden
                // text shares with its dots.
                let (theme, scale) = (cx.theme(), cx.scale());
                let layout = Self::layout_value(cx.text(), theme, &self.value, scale);
                let state = cx.state_mut::<EditState>();
                state.pointer_press(&self.value, &layout, offset, affinity, *clicks, shift);
                state.reset_blink(now);
                self.update_scroll(cx);
                cx.request_paint();
                Status::Handled
            }
            Event::PointerMoved { x, y } => {
                let over = self.over_eye(bounds, rtl, *x, *y);
                if self.password && cx.state_mut::<Reveal>().hovered != over {
                    cx.state_mut::<Reveal>().hovered = over;
                    cx.request_paint();
                }
                if cx.state_mut::<EditState>().dragging.is_none() {
                    return if over {
                        Status::Handled
                    } else {
                        Status::Ignored
                    };
                }
                let (offset, affinity, _) = self.hit(cx, *x, *y);
                let (theme, scale) = (cx.theme(), cx.scale());
                let layout = Self::layout_value(cx.text(), theme, &self.value, scale);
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
            Event::PointerLeft => {
                if self.password && cx.state_mut::<Reveal>().hovered {
                    cx.state_mut::<Reveal>().hovered = false;
                    cx.request_paint();
                }
                Status::Ignored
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

    #[test]
    fn hidden_text_shows_a_dot_per_grapheme_and_maps_offsets_both_ways() {
        // "e" with a combining accent is one grapheme of three bytes.
        let value = "ae\u{301}b";
        let dots = Dots::new(value, 15.0, 1.0);
        assert_eq!(dots.count(), 3);
        assert!((dots.advance - 14.0).abs() < f32::EPSILON);
        assert!((dots.x(0)).abs() < f32::EPSILON);
        assert!((dots.x(1) - dots.advance).abs() < f32::EPSILON);
        assert!((dots.x(4) - 2.0 * dots.advance).abs() < f32::EPSILON);
        assert!((dots.width() - 3.0 * dots.advance).abs() < f32::EPSILON);
        assert_eq!(dots.hit(-5.0), 0);
        assert_eq!(dots.hit(dots.advance * 1.4), 1);
        assert_eq!(dots.hit(dots.advance * 1.6), 4);
        assert_eq!(dots.hit(1000.0), value.len());
        assert_eq!(Dots::new("", 15.0, 1.0).count(), 0);
    }
}
