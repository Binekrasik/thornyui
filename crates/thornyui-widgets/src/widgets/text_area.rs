use crate::ui::StateView;
use crate::{
    event::{Cursor, Event, PointerButton},
    scroll::{
        ScrollAxes, ScrollPolicy, ScrollState, ScrollbarVisibility, selection_fill,
        wheel_line_height,
    },
    text_edit::{EditAction, EditState, Selection, handle_key, splice_preedit},
    ui::{Axis, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
    widgets::scroll_view::{capture_scrollbar_drag, request_frames},
};
use thornyui::{
    Affinity, Bounds, FontWeight, TextAlign, TextLayout, TextStyle, TextSystem, TextWrap, Theme,
    controls::{field_interior, field_surface},
    geometry::coordinate,
    theme::{CONTROL_RADIUS, LINE_HEIGHT, TEXT_CONTROL},
};

const PADDING_X: f32 = 15.0;
const PADDING_Y: f32 = 13.0;
const DEFAULT_WIDTH: f32 = 300.0;
const DEFAULT_LINES: usize = 5;
const CARET_WIDTH: f32 = 1.0;

type OnInput<M> = Box<dyn Fn(String) -> M>;

/// A multi-line text input box with selection, clipboard, undo/redo, IME preedit and internal
/// physics-based scrolling with animated overscroll and overlay scrollbars.
///
/// The application owns the text: the box shows `value` and reports edits through
/// [`on_input`](TextArea::on_input). Enter inserts a newline; `Ctrl+Enter` emits
/// [`on_submit`](TextArea::on_submit) when set.
pub struct TextArea<M> {
    placeholder: String,
    value: String,
    size: f32,
    wrap: TextWrap,
    visible_lines: usize,
    width: Option<f32>,
    height: Option<f32>,
    scrollbars: ScrollbarVisibility,
    on_input: Option<OnInput<M>>,
    on_submit: Option<M>,
}

/// A multi-line text input box showing `value`, or `placeholder` while empty.
pub fn text_area<M>(placeholder: impl Into<String>, value: impl Into<String>) -> TextArea<M> {
    TextArea {
        placeholder: placeholder.into(),
        value: value.into(),
        size: TEXT_CONTROL,
        wrap: TextWrap::WordOrGlyph,
        visible_lines: DEFAULT_LINES,
        width: None,
        height: None,
        scrollbars: ScrollbarVisibility::Auto,
        on_input: None,
        on_submit: None,
    }
}

impl<M: 'static> TextArea<M> {
    /// Makes the input box editable; `on_input` turns each edited value into a message.
    #[must_use]
    pub fn on_input(mut self, on_input: impl Fn(String) -> M + 'static) -> Self {
        self.on_input = Some(Box::new(on_input));
        self
    }

    /// The message sent when `Ctrl+Enter` is pressed.
    #[must_use]
    pub fn on_submit(mut self, message: M) -> Self {
        self.on_submit = Some(message);
        self
    }

    /// Font size in logical pixels before text scaling.
    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Wrapping mode. Defaults to [`TextWrap::WordOrGlyph`]; [`TextWrap::None`] enables
    /// horizontal scrolling as well as vertical scrolling.
    #[must_use]
    pub const fn wrap(mut self, wrap: TextWrap) -> Self {
        self.wrap = wrap;
        self
    }

    /// Number of visible lines used for the default height when [`height`](Self::height) is not
    /// set.
    #[must_use]
    pub const fn lines(mut self, lines: usize) -> Self {
        self.visible_lines = if lines == 0 { 1 } else { lines };
        self
    }

    /// Fixes the box's logical width.
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = (width.is_finite() && width >= 0.0).then_some(width);
        self
    }

    /// Fixes the box's logical height.
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = (height.is_finite() && height >= 0.0).then_some(height);
        self
    }

    /// When overlay scrollbars are shown.
    #[must_use]
    pub const fn scrollbars(mut self, visibility: ScrollbarVisibility) -> Self {
        self.scrollbars = visibility;
        self
    }

    fn content_bounds(bounds: Bounds) -> Bounds {
        bounds.inset(PADDING_X, PADDING_Y)
    }

    fn axes(&self) -> ScrollAxes {
        if matches!(self.wrap, TextWrap::None) {
            ScrollAxes::Both
        } else {
            ScrollAxes::Vertical
        }
    }

    fn style(&self, theme: &Theme) -> TextStyle {
        TextStyle {
            size: theme.text(self.size),
            weight: FontWeight::MEDIUM,
            family: thornyui::FontFamily::Sans,
            wrap: self.wrap,
            align: TextAlign::Start,
            direction: theme.direction,
            max_lines: None,
            line_height: LINE_HEIGHT,
        }
    }

    fn layout_text(
        &self,
        text: &mut TextSystem,
        theme: &Theme,
        content: &str,
        content_width: f32,
        scale: f32,
    ) -> std::sync::Arc<TextLayout> {
        let max_width = (!matches!(self.wrap, TextWrap::None)).then_some(content_width.max(1.0));
        text.layout_text(content, &self.style(theme), max_width, scale)
    }

    fn sync_scroll_and_caret(&self, cx: &mut EventCx<'_, M>, value: &str, scroll_to_caret: bool) {
        let bounds = cx.bounds();
        let content = Self::content_bounds(bounds);
        let theme = cx.theme();
        let scale = cx.scale();
        let layout = self.layout_text(cx.text(), theme, value, content.width, scale);
        let state = cx.state_mut::<TextAreaState>();
        state.scroll.set_bounds(
            layout.width() + CARET_WIDTH,
            layout.height(),
            content.width,
            content.height,
        );
        let sel = state.edit.ensure_selection(value, value.len());
        let caret = layout.caret_rect(sel.head, sel.affinity);
        if scroll_to_caret {
            let cur_y = state.scroll.y.offset;
            if caret.y < cur_y {
                state.scroll.y.set_offset_clamped(caret.y);
            } else if caret.bottom() > cur_y + content.height {
                state
                    .scroll
                    .y
                    .set_offset_clamped(caret.bottom() - content.height);
            }
            if self.axes().horizontal() {
                let cur_x = state.scroll.x.offset;
                if caret.x < cur_x {
                    state.scroll.x.set_offset_clamped(caret.x);
                } else if caret.right() > cur_x + content.width {
                    state
                        .scroll
                        .x
                        .set_offset_clamped(caret.right() - content.width);
                }
            }
        }
        let (ox, oy) = state.scroll.snapped_offset(scale);
        cx.set_ime_cursor(Bounds::new(
            PADDING_X + caret.x - ox,
            PADDING_Y + caret.y - oy,
            CARET_WIDTH,
            caret.height,
        ));
    }

    fn emit_edit(&self, cx: &mut EventCx<'_, M>, next: String) -> Status {
        let Some(on_input) = &self.on_input else {
            return Status::Handled;
        };
        self.sync_scroll_and_caret(cx, &next, true);
        cx.emit(on_input(next));
        Status::Handled
    }
}

#[derive(Clone, Debug, Default)]
struct TextAreaState {
    edit: EditState,
    scroll: ScrollState,
}

impl<M: Clone + 'static> Widget<M> for TextArea<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let width = if let Some(w) = self.width {
            w.min(available.width)
        } else if available.width.is_finite() {
            available.width
        } else {
            DEFAULT_WIDTH
        };
        let line_h = coordinate(cx.theme().line_height(self.size));
        #[expect(
            clippy::cast_precision_loss,
            reason = "visible line counts are small integers"
        )]
        let default_h = line_h * self.visible_lines as f32 + 2.0 * PADDING_Y;
        let height = self.height.unwrap_or(default_h).min(available.height);
        Size::new(width, height)
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let bounds = cx.bounds();
        let focused = cx.has_focus();
        let scale = cx.scene().scale();

        let levels = super::levels(cx);
        let edge = cx.animate("focus", f32::from(u8::from(focused)), &super::FOCUS_FADE);
        field_surface(
            cx.scene(),
            bounds,
            theme,
            coordinate(CONTROL_RADIUS),
            levels,
            edge,
        );

        let content = Self::content_bounds(bounds);
        // Text scrolls through the padding and is cut off at the field's edge.
        let clip = field_interior(cx.scene(), bounds, coordinate(CONTROL_RADIUS));
        let state = cx.state::<TextAreaState>();
        let sel = state.map_or_else(
            || Selection::caret(self.value.len(), Affinity::After),
            |s| s.edit.selection_for(&self.value, self.value.len()),
        );
        let preedit = state.map_or("", |s| s.edit.preedit.as_str());
        let show_caret =
            focused && state.is_none_or(|s| s.edit.caret_visible(cx.now(), cx.cursor_blink()));

        if self.value.is_empty() && preedit.is_empty() {
            let ph_layout =
                self.layout_text(cx.text(), theme, &self.placeholder, content.width, scale);
            cx.scene().push_rounded_clip(clip.0, clip.1);
            cx.scene()
                .text_layout(&ph_layout, content.x, content.y, theme.text_muted);
            if show_caret {
                cx.scene().fill(
                    Bounds::new(content.x, content.y, CARET_WIDTH, ph_layout.line_height()),
                    theme.text_primary,
                );
            }
            cx.scene().pop_clip();
            return;
        }

        let (shown, caret_offset, preedit_range) = splice_preedit(&self.value, sel, preedit);
        let layout = self.layout_text(cx.text(), theme, &shown, content.width, scale);
        let mut bar_state = state.map(|s| s.scroll.clone()).unwrap_or_default();
        bar_state.set_bounds(
            layout.width() + CARET_WIDTH,
            layout.height(),
            content.width,
            content.height,
        );
        let (ox, oy) = bar_state.snapped_offset(scale);
        self.paint_content(
            cx,
            clip,
            &layout,
            (content.x - ox, content.y - oy),
            sel,
            caret_offset,
            preedit_range,
            focused,
            show_caret,
        );

        if !cx.is_hovered() && bar_state.bar_drag.is_none() {
            bar_state.bar_hovered = None;
        }
        bar_state.paint_scrollbars(cx.scene(), bounds, theme, self.axes(), self.scrollbars);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        if let Some(status) = self.handle_scroll_events(cx, event) {
            return status;
        }
        self.handle_edit_events(cx, event)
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

    fn accepts_multiline_text(&self) -> bool {
        true
    }

    fn cursor(&self) -> Cursor {
        Cursor::Text
    }

    fn clips_children(&self) -> bool {
        true
    }

    fn is_flinging(&self, state: StateView<'_>) -> bool {
        state
            .get::<TextAreaState>()
            .is_some_and(|s| s.scroll.is_flinging())
    }

    fn next_wake(
        &self,
        state: StateView<'_>,
        now: std::time::Instant,
        blink: crate::text_edit::CursorBlink,
    ) -> Option<std::time::Instant> {
        state
            .get::<TextAreaState>()
            .and_then(|s| s.edit.next_blink_at(now, blink))
    }
}

impl<M: Clone + 'static> TextArea<M> {
    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper painting text, selection, preedit and caret"
    )]
    fn paint_content(
        &self,
        cx: &mut PaintCx<'_>,
        (clip, radius): (Bounds, f32),
        layout: &TextLayout,
        origin: (f32, f32),
        sel: Selection,
        caret_offset: usize,
        preedit_range: Option<std::ops::Range<usize>>,
        focused: bool,
        show_caret: bool,
    ) {
        let _ = self;
        let theme = cx.theme();
        let (origin_x, origin_y) = origin;
        cx.scene().push_rounded_clip(clip, radius);
        if focused && preedit_range.is_none() {
            let range = sel.range();
            if !range.is_empty() {
                let fill = selection_fill(theme);
                for rect in layout.selection_rects(range) {
                    // Lines can be a fractional number of pixels tall; whole pixels keep
                    // the translucent fill from doubling up where two lines meet.
                    let rect = Bounds::new(
                        origin_x + rect.x,
                        origin_y + rect.y,
                        rect.width,
                        rect.height,
                    );
                    let scale = cx.scene().scale();
                    cx.scene().fill(rect.snapped(scale), fill);
                }
            }
        }
        cx.scene()
            .text_layout(layout, origin_x, origin_y, theme.text_primary);
        if let Some(pr) = preedit_range {
            for rect in layout.selection_rects(pr) {
                cx.scene().fill(
                    Bounds::new(
                        origin_x + rect.x,
                        origin_y + rect.bottom() - 1.0,
                        rect.width,
                        1.0,
                    ),
                    theme.text_primary,
                );
            }
        }
        if show_caret {
            let caret = layout.caret_rect(caret_offset, sel.affinity);
            cx.scene().fill(
                Bounds::new(
                    origin_x + caret.x,
                    origin_y + caret.y,
                    CARET_WIDTH,
                    caret.height,
                ),
                theme.text_primary,
            );
        }
        cx.scene().pop_clip();
    }

    fn sync_scroll_bounds(&self, cx: &mut EventCx<'_, M>) {
        let content = Self::content_bounds(cx.bounds());
        let theme = cx.theme();
        let scale = cx.scale();
        let layout = self.layout_text(cx.text(), theme, &self.value, content.width, scale);
        cx.state_mut::<TextAreaState>().scroll.set_bounds(
            layout.width() + CARET_WIDTH,
            layout.height(),
            content.width,
            content.height,
        );
    }

    fn handle_scroll_events(&self, cx: &mut EventCx<'_, M>, event: &Event) -> Option<Status> {
        let now = cx.now();
        let scale = cx.scale();
        let reduce_motion = cx.reduce_motion();
        let axes = self.axes();
        let line_height = wheel_line_height(cx.theme());

        match *event {
            Event::Scroll(scroll) => {
                self.sync_scroll_bounds(cx);
                let state = cx.state_mut::<TextAreaState>();
                let handled = state.scroll.handle_scroll(
                    &scroll,
                    axes,
                    ScrollPolicy::OverflowOnly,
                    line_height,
                    now,
                    reduce_motion,
                    None,
                    None,
                );
                let anim = state.scroll.is_animating(self.scrollbars);
                if handled {
                    cx.request_paint();
                    if anim {
                        cx.request_animation_frame();
                    }
                    Some(Status::Handled)
                } else {
                    Some(Status::Ignored)
                }
            }
            Event::DragScrollStart { dx, dy, .. } => {
                self.sync_scroll_bounds(cx);
                let state = cx.state_mut::<TextAreaState>();
                let handled =
                    state
                        .scroll
                        .handle_drag_start(dx, dy, axes, ScrollPolicy::OverflowOnly, now);
                let anim = state.scroll.is_animating(self.scrollbars);
                if handled {
                    cx.request_paint();
                    if anim {
                        cx.request_animation_frame();
                    }
                    Some(Status::Handled)
                } else {
                    Some(Status::Ignored)
                }
            }
            Event::DragScrollMove { dx, dy, .. } => {
                self.sync_scroll_bounds(cx);
                cx.state_mut::<TextAreaState>().scroll.handle_drag_move(
                    dx,
                    dy,
                    axes,
                    ScrollPolicy::OverflowOnly,
                    now,
                );
                cx.request_paint();
                Some(Status::Handled)
            }
            Event::DragScrollEnd { .. } | Event::DragScrollCancel => {
                self.sync_scroll_bounds(cx);
                let state = cx.state_mut::<TextAreaState>();
                state.scroll.handle_drag_end(
                    axes,
                    ScrollPolicy::OverflowOnly,
                    now,
                    reduce_motion,
                    None,
                    None,
                );
                let anim = state.scroll.is_animating(self.scrollbars);
                cx.request_paint();
                if anim {
                    cx.request_animation_frame();
                }
                Some(Status::Handled)
            }
            Event::AnimationFrame { now: frame_now } => {
                self.sync_scroll_bounds(cx);
                let state = cx.state_mut::<TextAreaState>();
                let tick = state.scroll.tick(frame_now, scale, self.scrollbars);
                cx.request_paint();
                request_frames(cx, tick);
                Some(Status::Handled)
            }
            _ => None,
        }
    }

    fn handle_edit_events(&self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let now = cx.now();
        match event {
            Event::FocusGained => {
                let state = cx.state_mut::<TextAreaState>();
                state.edit.ensure_selection(&self.value, self.value.len());
                state.edit.reset_blink(now);
                self.sync_scroll_and_caret(cx, &self.value, false);
                cx.request_paint();
                Status::Handled
            }
            Event::FocusLost => {
                let state = cx.state_mut::<TextAreaState>();
                state.edit.preedit.clear();
                state.edit.pointer_release();
                state.scroll.scrollbar_release();
                cx.clear_ime_cursor();
                cx.request_paint();
                Status::Handled
            }
            Event::PointerPressed {
                x,
                y,
                button: PointerButton::Left,
                clicks,
            } => self.handle_pointer_press(cx, *x, *y, *clicks),
            Event::PointerMoved { x, y } => self.handle_pointer_move(cx, *x, *y),
            Event::PointerPressed { .. }
            | Event::PointerReleased { .. }
            | Event::PointerCancelled => {
                let state = cx.state_mut::<TextAreaState>();
                state.edit.pointer_release();
                let released = state.scroll.scrollbar_release();
                let unhovered = matches!(event, Event::PointerCancelled)
                    && state.scroll.clear_scrollbar_hover();
                if released || unhovered {
                    self.let_go_of_scrollbar(cx);
                }
                Status::Handled
            }
            Event::PointerLeft => {
                if cx
                    .state_mut::<TextAreaState>()
                    .scroll
                    .clear_scrollbar_hover()
                {
                    self.let_go_of_scrollbar(cx);
                }
                Status::Ignored
            }
            Event::Key(key) if key.pressed => self.handle_key_event(cx, key),
            Event::Text(typed) => {
                if self.on_input.is_none() {
                    return Status::Ignored;
                }
                let clean: String = typed
                    .chars()
                    .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
                    .collect();
                let next = cx.state_mut::<TextAreaState>().edit.insert_text(
                    &self.value,
                    &clean,
                    now,
                    true,
                );
                self.emit_edit(cx, next)
            }
            Event::Paste(pasted) => {
                if self.on_input.is_none() {
                    return Status::Ignored;
                }
                let clean = pasted.replace("\r\n", "\n").replace('\r', "\n");
                let next = cx.state_mut::<TextAreaState>().edit.insert_text(
                    &self.value,
                    &clean,
                    now,
                    false,
                );
                self.emit_edit(cx, next)
            }
            Event::Preedit(preedit) => {
                let state = cx.state_mut::<TextAreaState>();
                state.edit.preedit.clone_from(preedit);
                state.edit.reset_blink(now);
                cx.request_paint();
                Status::Handled
            }
            _ => Status::Ignored,
        }
    }

    fn handle_pointer_press(&self, cx: &mut EventCx<'_, M>, x: f32, y: f32, clicks: u32) -> Status {
        let now = cx.now();
        let bounds = cx.bounds();
        let content = Self::content_bounds(bounds);
        let theme = cx.theme();
        let scale = cx.scale();
        let axes = self.axes();
        let reduce_motion = cx.reduce_motion();
        self.sync_scroll_bounds(cx);
        let bar_handled = {
            let state = cx.state_mut::<TextAreaState>();
            let hit = state.scroll.scrollbar_press(
                bounds,
                axes,
                self.scrollbars,
                (x, y),
                now,
                reduce_motion,
            );
            (hit, state.scroll.is_animating(self.scrollbars))
        };
        if bar_handled.0 {
            capture_scrollbar_drag(cx, true);
            cx.request_paint();
            if bar_handled.1 {
                cx.request_animation_frame();
            }
            return Status::Handled;
        }
        let layout = self.layout_text(cx.text(), theme, &self.value, content.width, scale);
        let shift = cx.modifiers().shift;
        let state = cx.state_mut::<TextAreaState>();
        let (ox, oy) = state.scroll.snapped_offset(scale);
        let (offset, affinity) = layout.hit(x - content.x + ox, y - content.y + oy);
        state
            .edit
            .pointer_press(&self.value, &layout, offset, affinity, clicks, shift);
        state.edit.reset_blink(now);
        self.sync_scroll_and_caret(cx, &self.value, true);
        cx.request_paint();
        Status::Handled
    }

    /// Repaints the scrollbar after hover or a thumb drag let go of it, and lets it pause and
    /// fade.
    fn let_go_of_scrollbar(&self, cx: &mut EventCx<'_, M>) {
        let anim = cx
            .state_mut::<TextAreaState>()
            .scroll
            .is_animating(self.scrollbars);
        cx.request_paint();
        if anim {
            cx.request_animation_frame();
        }
    }

    fn handle_pointer_move(&self, cx: &mut EventCx<'_, M>, x: f32, y: f32) -> Status {
        let now = cx.now();
        let bounds = cx.bounds();
        let content = Self::content_bounds(bounds);
        let theme = cx.theme();
        let scale = cx.scale();
        let axes = self.axes();
        self.sync_scroll_bounds(cx);
        let (consumed, changed, anim, dragging_text) = {
            let state = cx.state_mut::<TextAreaState>();
            let (c, ch) = state
                .scroll
                .scrollbar_move(bounds, axes, self.scrollbars, x, y, now);
            (
                c,
                ch,
                state.scroll.is_animating(self.scrollbars),
                state.edit.dragging.is_some(),
            )
        };
        if consumed {
            cx.request_paint();
            if anim {
                cx.request_animation_frame();
            }
            return Status::Handled;
        }
        if changed {
            cx.request_paint();
            if anim {
                cx.request_animation_frame();
            }
        }
        if !dragging_text {
            return Status::Ignored;
        }
        let layout = self.layout_text(cx.text(), theme, &self.value, content.width, scale);
        let state = cx.state_mut::<TextAreaState>();
        let (ox, oy) = state.scroll.snapped_offset(scale);
        let (offset, affinity) = layout.hit(x - content.x + ox, y - content.y + oy);
        if state
            .edit
            .pointer_drag(&self.value, &layout, offset, affinity)
        {
            state.edit.reset_blink(now);
            self.sync_scroll_and_caret(cx, &self.value, true);
            cx.request_paint();
        }
        Status::Handled
    }

    fn handle_key_event(&self, cx: &mut EventCx<'_, M>, key: &crate::event::KeyEvent) -> Status {
        let now = cx.now();
        let content = Self::content_bounds(cx.bounds());
        let theme = cx.theme();
        let scale = cx.scale();
        let layout = self.layout_text(cx.text(), theme, &self.value, content.width, scale);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "viewport line count is a small integer"
        )]
        let page_lines = ((content.height / layout.line_height().max(1.0)).floor() as isize).max(1);
        let editable = self.on_input.is_some();
        let action = {
            let state = cx.state_mut::<TextAreaState>();
            handle_key(
                &self.value,
                &mut state.edit,
                &layout,
                key,
                editable,
                true,
                page_lines,
                now,
            )
        };
        match action {
            EditAction::Ignored => Status::Ignored,
            EditAction::Unchanged => Status::Handled,
            EditAction::Moved => {
                self.sync_scroll_and_caret(cx, &self.value, true);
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
