//! Shared text selection, cursor motion, word/paragraph boundaries and undo/redo logic.
//!
//! Used by selectable [`Text`](crate::widgets::Text), single-line
//! [`TextInput`](crate::widgets::TextInput) and multi-line
//! [`TextArea`](crate::widgets::TextArea).
use crate::event::{Key, KeyEvent};
use std::{
    ops::Range,
    time::{Duration, Instant},
};
use thornyui::{Affinity, TextLayout};
use unicode_segmentation::UnicodeSegmentation;

/// Maximum entries retained in the undo stack per text widget.
const MAX_UNDO: usize = 128;
/// Most bytes of removed and inserted text the undo and redo stacks of one widget keep together.
/// Older steps are forgotten first, so pasting a huge text costs at most this much history.
const MAX_UNDO_BYTES: usize = 4 << 20;
/// Window during which consecutive single-character inserts coalesce into one undo step.
const UNDO_COALESCE_WINDOW: Duration = Duration::from_millis(750);
/// Default full blink cycle (matches GTK / GNOME 1200 ms).
const DEFAULT_BLINK_PERIOD: Duration = Duration::from_millis(1200);
/// Default idle timeout after which the caret stays solidly visible.
const DEFAULT_BLINK_TIMEOUT: Duration = Duration::from_secs(10);
/// Shortest full blink cycle [`CursorBlink::new`] accepts.
const MIN_BLINK_PERIOD: Duration = Duration::from_millis(200);
/// Longest full blink cycle [`CursorBlink::new`] accepts.
const MAX_BLINK_PERIOD: Duration = Duration::from_secs(10);

/// Text cursor blink cadence and idle timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorBlink {
    /// Full blink cycle (visible for the first half, hidden for the second half).
    /// `None` disables blinking so the caret stays steadily visible.
    pub period: Option<Duration>,
    /// Idle duration after the last caret activity before blinking stops and the caret stays
    /// steadily visible. `None` blinks indefinitely while focused.
    pub timeout: Option<Duration>,
}

impl Default for CursorBlink {
    fn default() -> Self {
        Self {
            period: Some(DEFAULT_BLINK_PERIOD),
            timeout: Some(DEFAULT_BLINK_TIMEOUT),
        }
    }
}

impl CursorBlink {
    /// A steadily visible text cursor that never blinks.
    #[must_use]
    pub const fn disabled() -> Self {
        Self {
            period: None,
            timeout: None,
        }
    }

    /// A cursor blinking with full cycle `period` (half on, half off), clamped to a sensible range.
    #[must_use]
    pub fn new(period: Duration) -> Self {
        if period.is_zero() {
            return Self::disabled();
        }
        let clamped = period.clamp(MIN_BLINK_PERIOD, MAX_BLINK_PERIOD);
        Self {
            period: Some(clamped),
            timeout: None,
        }
    }

    /// Sets the idle timeout after which the cursor stays steadily visible.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.timeout = timeout;
        self
    }

    fn half_period(self) -> Option<Duration> {
        let period = self.period?;
        if period.is_zero() {
            return None;
        }
        Some((period / 2).max(Duration::from_millis(50)))
    }
}

/// A byte-offset selection range with an active caret (`head`) and wrap [`Affinity`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// Fixed end of the selection (equals `head` when nothing is selected).
    pub anchor: usize,
    /// Moving end of the selection where the caret sits.
    pub head: usize,
    /// Visual line affinity at a soft wrap boundary.
    pub affinity: Affinity,
}

impl Selection {
    /// A collapsed caret at `offset`.
    pub const fn caret(offset: usize, affinity: Affinity) -> Self {
        Self {
            anchor: offset,
            head: offset,
            affinity,
        }
    }

    /// Whether no characters are selected.
    pub const fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    /// Ordered byte range `start..end`.
    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    /// Clamps both endpoints to valid UTF-8 character boundaries in `text`.
    #[must_use]
    pub fn clamped(self, text: &str) -> Self {
        Self {
            anchor: text.floor_char_boundary(self.anchor.min(text.len())),
            head: text.floor_char_boundary(self.head.min(text.len())),
            affinity: self.affinity,
        }
    }
}

/// How an active pointer drag extends the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragMode {
    /// Single click + drag: extends by grapheme.
    Character,
    /// Double click + drag: extends by word.
    Word,
    /// Triple click + drag: extends by paragraph.
    Paragraph,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum EditKind {
    #[default]
    Other,
    Insert,
    Delete,
}

/// One undoable step: at byte `start`, `removed` was replaced by `inserted`.
///
/// Steps store only the text they changed, so a long document costs no more per step than a
/// short one.
#[derive(Clone, Debug)]
struct Delta {
    start: usize,
    removed: String,
    inserted: String,
    /// The selection before the step, restored by undo.
    selection: Selection,
}

impl Delta {
    fn bytes(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }

    /// Whether `next`, an edit of the same kind right after this one, continues it: typing at
    /// its end, or deleting backward or forward from where it left the caret.
    fn continues(&self, kind: EditKind, range: &Range<usize>, inserted: &str) -> bool {
        match kind {
            EditKind::Insert => {
                range.is_empty()
                    && self.removed.is_empty()
                    && range.start == self.start + self.inserted.len()
                    && !inserted.is_empty()
            }
            EditKind::Delete => {
                self.inserted.is_empty()
                    && inserted.is_empty()
                    && (range.end == self.start || range.start == self.start)
            }
            EditKind::Other => false,
        }
    }

    /// Folds `next`, which [`Delta::continues`] this step, into it.
    fn extend(&mut self, value: &str, range: Range<usize>, inserted: &str) {
        if !inserted.is_empty() {
            self.inserted.push_str(inserted);
        } else if range.end == self.start {
            // Backspace: the removed text grows at the front.
            self.removed.insert_str(0, &value[range.clone()]);
            self.start = range.start;
        } else {
            self.removed.push_str(&value[range]);
        }
    }
}

/// Undo and redo steps with their total size bounded.
#[derive(Clone, Debug, Default)]
struct History {
    undo: std::collections::VecDeque<Delta>,
    redo: Vec<Delta>,
    bytes: usize,
}

impl History {
    fn push_undo(&mut self, delta: Delta) {
        self.bytes += delta.bytes();
        self.undo.push_back(delta);
        while self.undo.len() > MAX_UNDO || (self.bytes > MAX_UNDO_BYTES && self.undo.len() > 1) {
            if let Some(old) = self.undo.pop_front() {
                self.bytes -= old.bytes();
            }
        }
    }

    fn clear_redo(&mut self) {
        for delta in self.redo.drain(..) {
            self.bytes -= delta.bytes();
        }
    }

    fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.bytes = 0;
    }
}

/// Retained selection, drag, preedit and undo/redo state for any text widget.
#[derive(Clone, Debug, Default)]
pub struct EditState {
    /// Current selection and caret.
    pub selection: Selection,
    /// Whether `selection` has been initialized for this widget.
    pub initialized: bool,
    /// Preferred horizontal caret coordinate (logical px) while moving vertically.
    pub preferred_x: Option<f32>,
    /// Uncommitted input-method text shown at the caret.
    pub preedit: String,
    /// Active mouse selection drag mode.
    pub dragging: Option<DragMode>,
    /// Anchor unit range when dragging in word or paragraph mode.
    pub drag_anchor: Range<usize>,
    /// Horizontal scroll offset for single-line fields.
    pub scroll_x: f32,
    /// Whether the text is hidden, as in a password field: it then counts as one word, so
    /// moving or deleting by word and double-click selection give nothing away about its
    /// spaces.
    pub secret: bool,
    history: History,
    last_edit_kind: EditKind,
    last_edit_at: Option<Instant>,
    caret_moved_at: Option<Instant>,
}

/// Result of handling a key event in [`handle_key`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditAction {
    /// Key was not handled by text editing.
    Ignored,
    /// Selection or caret moved; repaint and keep caret visible.
    Moved,
    /// The key was handled and nothing changed: a held key repeating a command that runs once
    /// per press.
    Unchanged,
    /// Text content changed; emit the new value.
    Edited(String),
    /// Copy the selected text to the clipboard.
    Copy(String),
    /// Cut the selected text: copy `copied` and emit `value`.
    Cut {
        /// Remaining text after removing the selection.
        value: String,
        /// Removed selection text to copy.
        copied: String,
    },
    /// Request clipboard text to paste.
    Paste,
    /// Submit the input (Enter in single-line, Ctrl+Enter in multi-line).
    Submit,
}

impl EditState {
    /// Returns the clamped selection, initializing it to `default_offset` on first use.
    pub fn ensure_selection(&mut self, value: &str, default_offset: usize) -> Selection {
        if self.initialized {
            self.selection = self.selection.clamped(value);
        } else {
            self.selection = Selection::caret(default_offset, Affinity::After).clamped(value);
            self.initialized = true;
        }
        self.selection
    }

    /// Clamped selection without mutating (for painting).
    pub fn selection_for(&self, value: &str, default_offset: usize) -> Selection {
        if self.initialized {
            self.selection.clamped(value)
        } else {
            Selection::caret(default_offset, Affinity::After).clamped(value)
        }
    }

    /// The word around `offset` for double-click selection: the whole text while it is secret.
    fn word_at(&self, value: &str, offset: usize) -> Range<usize> {
        if self.secret {
            0..value.len()
        } else {
            word_range_at(value, offset)
        }
    }

    /// The start of the word before `offset`: the start of the text while it is secret.
    fn word_before(&self, value: &str, offset: usize) -> usize {
        if self.secret {
            0
        } else {
            previous_word(value, offset)
        }
    }

    /// The end of the word after `offset`: the end of the text while it is secret.
    fn word_after(&self, value: &str, offset: usize) -> usize {
        if self.secret {
            value.len()
        } else {
            next_word(value, offset)
        }
    }

    /// Starts a pointer selection press at `(offset, affinity)` with click count `clicks`.
    pub fn pointer_press(
        &mut self,
        value: &str,
        layout: &TextLayout,
        offset: usize,
        affinity: Affinity,
        clicks: u32,
        shift: bool,
    ) {
        self.preferred_x = None;
        self.initialized = true;
        self.break_undo_group();
        let offset = value.floor_char_boundary(offset.min(value.len()));
        if shift {
            let anchor = self.selection.clamped(value).anchor;
            self.selection = Selection {
                anchor,
                head: offset,
                affinity,
            };
            self.dragging = Some(DragMode::Character);
            self.drag_anchor = anchor..anchor;
            return;
        }
        match (clicks - 1) % 3 {
            0 => {
                self.selection = Selection::caret(offset, affinity);
                self.dragging = Some(DragMode::Character);
                self.drag_anchor = offset..offset;
            }
            1 => {
                let range = self.word_at(value, offset);
                self.selection = Selection {
                    anchor: range.start,
                    head: range.end,
                    affinity: Affinity::Before,
                };
                self.dragging = Some(DragMode::Word);
                self.drag_anchor = range;
            }
            _ => {
                let range = layout.paragraph_bounds(offset);
                self.selection = Selection {
                    anchor: range.start,
                    head: range.end,
                    affinity: Affinity::Before,
                };
                self.dragging = Some(DragMode::Paragraph);
                self.drag_anchor = range;
            }
        }
    }

    /// Updates selection while dragging the pointer to `(offset, affinity)`.
    /// Returns `true` if the selection changed.
    pub fn pointer_drag(
        &mut self,
        value: &str,
        layout: &TextLayout,
        offset: usize,
        affinity: Affinity,
    ) -> bool {
        let Some(mode) = self.dragging else {
            return false;
        };
        let offset = value.floor_char_boundary(offset.min(value.len()));
        let previous = self.selection;
        match mode {
            DragMode::Character => {
                self.selection.head = offset;
                self.selection.affinity = affinity;
            }
            DragMode::Word => {
                let unit = self.word_at(value, offset);
                self.extend_unit_selection(unit);
            }
            DragMode::Paragraph => {
                let unit = layout.paragraph_bounds(offset);
                self.extend_unit_selection(unit);
            }
        }
        self.selection != previous
    }

    fn extend_unit_selection(&mut self, unit: Range<usize>) {
        if unit.start < self.drag_anchor.start {
            self.selection = Selection {
                anchor: self.drag_anchor.end,
                head: unit.start,
                affinity: Affinity::After,
            };
        } else {
            self.selection = Selection {
                anchor: self.drag_anchor.start,
                head: unit.end,
                affinity: Affinity::Before,
            };
        }
    }

    /// Ends any active pointer drag.
    pub const fn pointer_release(&mut self) {
        self.dragging = None;
    }

    /// Starts a fresh undo group for subsequent edits.
    pub const fn break_undo_group(&mut self) {
        self.last_edit_kind = EditKind::Other;
        self.last_edit_at = None;
    }

    /// Resets the cursor blink cycle so the caret is immediately visible at `now`.
    pub const fn reset_blink(&mut self, now: Instant) {
        self.caret_moved_at = Some(now);
    }

    /// Whether the text caret should be drawn at `now` for the given `blink` cadence.
    #[must_use]
    pub fn caret_visible(&self, now: Instant, blink: CursorBlink) -> bool {
        let Some(half) = blink.half_period() else {
            return true;
        };
        if !self.selection.is_empty() || !self.preedit.is_empty() {
            return true;
        }
        let Some(base) = self.caret_moved_at else {
            return true;
        };
        let elapsed = now.saturating_duration_since(base);
        if blink.timeout.is_some_and(|timeout| elapsed >= timeout) {
            return true;
        }
        (elapsed.as_nanos() / half.as_nanos()).is_multiple_of(2)
    }

    /// The next instant when the caret's visibility will flip, or `None` if it is steady.
    #[must_use]
    pub fn next_blink_at(&self, now: Instant, blink: CursorBlink) -> Option<Instant> {
        let half = blink.half_period()?;
        if !self.selection.is_empty() || !self.preedit.is_empty() {
            return None;
        }
        let base = self.caret_moved_at?;
        let elapsed = now.saturating_duration_since(base);
        if blink.timeout.is_some_and(|timeout| elapsed >= timeout) {
            return None;
        }
        let half_ns = half.as_nanos();
        let next_step = u32::try_from(elapsed.as_nanos() / half_ns + 1).ok()?;
        let mut next = base + half.saturating_mul(next_step);
        if let Some(timeout) = blink.timeout {
            let stop_at = base + timeout;
            if next > stop_at {
                next = stop_at;
            }
        }
        Some(next)
    }

    /// Inserts `inserted` replacing the current selection, recording an undo snapshot.
    pub fn insert_text(
        &mut self,
        value: &str,
        inserted: &str,
        now: Instant,
        coalesce: bool,
    ) -> String {
        let sel = self.ensure_selection(value, value.len());
        let range = sel.range();
        let kind = if coalesce && range.is_empty() && inserted.chars().count() == 1 {
            EditKind::Insert
        } else {
            EditKind::Other
        };
        let (next, new_caret) = self.edit(value, sel, range, inserted, kind, now);
        self.selection = Selection::caret(new_caret, Affinity::After);
        self.preferred_x = None;
        self.preedit.clear();
        self.reset_blink(now);
        next
    }

    /// Replaces `range` of `value` with `inserted`, recording the step for undo, and returns the
    /// new value and the byte offset after the inserted text.
    ///
    /// Steps of the same `kind` close together in time and place merge into one undo step, so
    /// undo takes back a typed word or a run of deletions at once.
    fn edit(
        &mut self,
        value: &str,
        selection: Selection,
        range: Range<usize>,
        inserted: &str,
        kind: EditKind,
        now: Instant,
    ) -> (String, usize) {
        let start = value.floor_char_boundary(range.start.min(value.len()));
        let end = value
            .floor_char_boundary(range.end.min(value.len()))
            .max(start);
        let range = start..end;
        let recent = self
            .last_edit_at
            .is_some_and(|at| now.saturating_duration_since(at) <= UNDO_COALESCE_WINDOW);
        let history = &mut self.history;
        match history.undo.back_mut() {
            Some(last)
                if kind == self.last_edit_kind
                    && recent
                    && last.continues(kind, &range, inserted) =>
            {
                let before = last.bytes();
                last.extend(value, range.clone(), inserted);
                history.bytes += last.bytes() - before;
            }
            _ => history.push_undo(Delta {
                start,
                removed: value[range.clone()].to_owned(),
                inserted: inserted.to_owned(),
                selection,
            }),
        }
        history.clear_redo();
        self.last_edit_kind = kind;
        self.last_edit_at = Some(now);
        replace_range(value, range, inserted)
    }

    fn apply_undo(&mut self, value: &str) -> Option<String> {
        let delta = self.history.undo.pop_back()?;
        let changed = delta.start..delta.start + delta.inserted.len();
        if value.get(changed.clone()) != Some(delta.inserted.as_str()) {
            // The application changed the text some other way; the history no longer fits it.
            self.history.clear();
            return None;
        }
        let (next, _) = replace_range(value, changed, &delta.removed);
        self.selection = delta.selection.clamped(&next);
        self.preferred_x = None;
        self.last_edit_kind = EditKind::Other;
        self.last_edit_at = None;
        self.history.redo.push(delta);
        Some(next)
    }

    fn apply_redo(&mut self, value: &str) -> Option<String> {
        let delta = self.history.redo.pop()?;
        let changed = delta.start..delta.start + delta.removed.len();
        if value.get(changed.clone()) != Some(delta.removed.as_str()) {
            self.history.clear();
            return None;
        }
        let (next, caret) = replace_range(value, changed, &delta.inserted);
        self.selection = Selection::caret(caret, Affinity::After);
        self.preferred_x = None;
        self.last_edit_kind = EditKind::Other;
        self.last_edit_at = None;
        self.history.undo.push_back(delta);
        Some(next)
    }
}

/// Handles keyboard navigation, selection, clipboard shortcuts, undo/redo and editing.
///
/// A held key repeats everything except select all, copy and cut, which return
/// [`EditAction::Unchanged`] on repeats. Widgets submit only on a press that is not a repeat.
#[expect(
    clippy::too_many_arguments,
    reason = "pure key handler taking text, state, layout and editing flags"
)]
pub fn handle_key(
    value: &str,
    state: &mut EditState,
    layout: &TextLayout,
    key: &KeyEvent,
    editable: bool,
    multiline: bool,
    viewport_lines: isize,
    now: Instant,
) -> EditAction {
    let sel = state.ensure_selection(value, value.len());
    let shift = key.modifiers.shift;
    let ctrl = key.modifiers.control;

    if ctrl
        && !key.modifiers.alt
        && !key.modifiers.logo
        && let Some(action) = handle_shortcut(value, state, sel, key, editable, multiline, now)
    {
        if matches!(action, EditAction::Moved) {
            state.break_undo_group();
        }
        if !matches!(
            action,
            EditAction::Ignored | EditAction::Unchanged | EditAction::Copy(_)
        ) {
            state.reset_blink(now);
        }
        return action;
    }

    let action = match key.key {
        Key::ArrowLeft => move_horizontal(value, state, sel, false, ctrl, shift),
        Key::ArrowRight => move_horizontal(value, state, sel, true, ctrl, shift),
        Key::ArrowUp if multiline => move_vertical(value, state, layout, sel, -1, shift),
        Key::ArrowDown if multiline => move_vertical(value, state, layout, sel, 1, shift),
        Key::PageUp if multiline => {
            move_vertical(value, state, layout, sel, -viewport_lines.max(1), shift)
        }
        Key::PageDown if multiline => {
            move_vertical(value, state, layout, sel, viewport_lines.max(1), shift)
        }
        Key::Home => {
            let target = if ctrl {
                0
            } else {
                layout.visual_line_bounds(sel.head, sel.affinity).start
            };
            move_to(state, sel, target, Affinity::After, shift)
        }
        Key::End => {
            let target = if ctrl {
                value.len()
            } else {
                layout.visual_line_bounds(sel.head, sel.affinity).end
            };
            move_to(state, sel, target, Affinity::Before, shift)
        }
        Key::Backspace if editable => delete_backward(value, state, sel, ctrl, now),
        Key::Delete if editable => delete_forward(value, state, sel, ctrl, now),
        Key::Enter if editable => {
            if multiline {
                let next = state.insert_text(value, "\n", now, false);
                EditAction::Edited(next)
            } else {
                EditAction::Submit
            }
        }
        _ => EditAction::Ignored,
    };
    if matches!(action, EditAction::Moved) {
        state.break_undo_group();
    }
    if !matches!(action, EditAction::Ignored | EditAction::Copy(_)) {
        state.reset_blink(now);
    }
    action
}

fn handle_shortcut(
    value: &str,
    state: &mut EditState,
    sel: Selection,
    key: &KeyEvent,
    editable: bool,
    multiline: bool,
    now: Instant,
) -> Option<EditAction> {
    if key.key == Key::Enter && multiline && editable {
        return Some(EditAction::Submit);
    }
    // Matched by position as well as by character, so Ctrl+C copies on Cyrillic or Greek
    // layouts too.
    let ch = key.shortcut()?;
    match ch {
        'a' | 'c' if key.repeat => Some(EditAction::Unchanged),
        'x' if editable && key.repeat => Some(EditAction::Unchanged),
        'a' => {
            state.selection = Selection {
                anchor: 0,
                head: value.len(),
                affinity: Affinity::Before,
            };
            state.preferred_x = None;
            Some(EditAction::Moved)
        }
        'c' => {
            let range = sel.range();
            if range.is_empty() {
                Some(EditAction::Moved)
            } else {
                Some(EditAction::Copy(value[range].to_owned()))
            }
        }
        'x' if editable => {
            let range = sel.range();
            if range.is_empty() {
                Some(EditAction::Moved)
            } else {
                let copied = value[range.clone()].to_owned();
                let (next, caret) = state.edit(value, sel, range, "", EditKind::Other, now);
                state.selection = Selection::caret(caret, Affinity::After);
                state.preferred_x = None;
                Some(EditAction::Cut {
                    value: next,
                    copied,
                })
            }
        }
        'v' if editable => Some(EditAction::Paste),
        'z' if editable && key.modifiers.shift => Some(
            state
                .apply_redo(value)
                .map_or(EditAction::Moved, EditAction::Edited),
        ),
        'z' if editable => Some(
            state
                .apply_undo(value)
                .map_or(EditAction::Moved, EditAction::Edited),
        ),
        'y' if editable => Some(
            state
                .apply_redo(value)
                .map_or(EditAction::Moved, EditAction::Edited),
        ),
        _ => None,
    }
}

fn move_to(
    state: &mut EditState,
    sel: Selection,
    target: usize,
    affinity: Affinity,
    shift: bool,
) -> EditAction {
    state.preferred_x = None;
    state.selection = if shift {
        Selection {
            anchor: sel.anchor,
            head: target,
            affinity,
        }
    } else {
        Selection::caret(target, affinity)
    };
    EditAction::Moved
}

fn move_horizontal(
    value: &str,
    state: &mut EditState,
    sel: Selection,
    forward: bool,
    by_word: bool,
    shift: bool,
) -> EditAction {
    state.preferred_x = None;
    if !shift && !sel.is_empty() && !by_word {
        let range = sel.range();
        let target = if forward { range.end } else { range.start };
        state.selection = Selection::caret(target, Affinity::After);
        return EditAction::Moved;
    }
    let target = match (forward, by_word) {
        (false, false) => previous_grapheme(value, sel.head),
        (true, false) => next_grapheme(value, sel.head),
        (false, true) => state.word_before(value, sel.head),
        (true, true) => state.word_after(value, sel.head),
    };
    move_to(state, sel, target, Affinity::After, shift)
}

fn move_vertical(
    value: &str,
    state: &mut EditState,
    layout: &TextLayout,
    sel: Selection,
    delta_lines: isize,
    shift: bool,
) -> EditAction {
    let base = if !shift && !sel.is_empty() {
        let range = sel.range();
        if delta_lines < 0 {
            range.start
        } else {
            range.end
        }
    } else {
        sel.head
    };
    let (next, affinity, pref_x) =
        layout.move_vertical(base, sel.affinity, state.preferred_x, delta_lines);
    let next = value.floor_char_boundary(next.min(value.len()));
    state.preferred_x = Some(pref_x);
    state.selection = if shift {
        Selection {
            anchor: sel.anchor,
            head: next,
            affinity,
        }
    } else {
        Selection::caret(next, affinity)
    };
    EditAction::Moved
}

fn delete_backward(
    value: &str,
    state: &mut EditState,
    sel: Selection,
    by_word: bool,
    now: Instant,
) -> EditAction {
    if !sel.is_empty() {
        let range = sel.range();
        let (next, caret) = state.edit(value, sel, range, "", EditKind::Other, now);
        state.selection = Selection::caret(caret, Affinity::After);
        state.preferred_x = None;
        return EditAction::Edited(next);
    }
    if sel.head == 0 {
        return EditAction::Moved;
    }
    let start = if by_word {
        state.word_before(value, sel.head)
    } else {
        previous_grapheme(value, sel.head)
    };
    let kind = if by_word {
        EditKind::Other
    } else {
        EditKind::Delete
    };
    let (next, caret) = state.edit(value, sel, start..sel.head, "", kind, now);
    state.selection = Selection::caret(caret, Affinity::After);
    state.preferred_x = None;
    EditAction::Edited(next)
}

fn delete_forward(
    value: &str,
    state: &mut EditState,
    sel: Selection,
    by_word: bool,
    now: Instant,
) -> EditAction {
    if !sel.is_empty() {
        let range = sel.range();
        let (next, caret) = state.edit(value, sel, range, "", EditKind::Other, now);
        state.selection = Selection::caret(caret, Affinity::After);
        state.preferred_x = None;
        return EditAction::Edited(next);
    }
    if sel.head >= value.len() {
        return EditAction::Moved;
    }
    let end = if by_word {
        state.word_after(value, sel.head)
    } else {
        next_grapheme(value, sel.head)
    };
    let kind = if by_word {
        EditKind::Other
    } else {
        EditKind::Delete
    };
    let (next, caret) = state.edit(value, sel, sel.head..end, "", kind, now);
    state.selection = Selection::caret(caret, Affinity::After);
    state.preferred_x = None;
    EditAction::Edited(next)
}

/// Splices `preedit` into `value` replacing `sel`, returning `(display_text, caret_offset,
/// preedit_byte_range)`.
pub fn splice_preedit(
    value: &str,
    sel: Selection,
    preedit: &str,
) -> (String, usize, Option<Range<usize>>) {
    if preedit.is_empty() {
        (value.to_owned(), sel.head, None)
    } else {
        let range = sel.range();
        let mut s = String::with_capacity(value.len() - range.len() + preedit.len());
        s.push_str(&value[..range.start]);
        s.push_str(preedit);
        s.push_str(&value[range.end..]);
        let end = range.start + preedit.len();
        (s, end, Some(range.start..end))
    }
}

/// Replaces `range` in `value` with `inserted` and returns `(new_string, caret_after_insert)`.
pub fn replace_range(value: &str, range: Range<usize>, inserted: &str) -> (String, usize) {
    let start = value.floor_char_boundary(range.start.min(value.len()));
    let end = value.floor_char_boundary(range.end.min(value.len()));
    let mut out = String::with_capacity(value.len() - (end - start) + inserted.len());
    out.push_str(&value[..start]);
    out.push_str(inserted);
    out.push_str(&value[end..]);
    (out, start + inserted.len())
}

/// Byte offset of the grapheme cluster immediately before `offset`.
pub fn previous_grapheme(value: &str, offset: usize) -> usize {
    let offset = value.floor_char_boundary(offset.min(value.len()));
    value[..offset]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(index, _)| index)
}

/// Byte offset immediately after the grapheme cluster starting at `offset`.
pub fn next_grapheme(value: &str, offset: usize) -> usize {
    let offset = value.floor_char_boundary(offset.min(value.len()));
    value[offset..]
        .graphemes(true)
        .next()
        .map_or(offset, |grapheme| offset + grapheme.len())
}

/// Byte offset of the start of the previous word before `offset`.
pub fn previous_word(value: &str, offset: usize) -> usize {
    let offset = value.floor_char_boundary(offset.min(value.len()));
    let before = value[..offset].trim_end();
    before
        .char_indices()
        .rev()
        .find(|(_, character)| character.is_whitespace())
        .map_or(0, |(index, character)| index + character.len_utf8())
}

/// Byte offset of the end of the next word after `offset`.
pub fn next_word(value: &str, offset: usize) -> usize {
    let offset = value.floor_char_boundary(offset.min(value.len()));
    let after = &value[offset..];
    let word_start = after.len() - after.trim_start().len();
    after[word_start..]
        .char_indices()
        .find(|(_, character)| character.is_whitespace())
        .map_or(value.len(), |(index, _)| offset + word_start + index)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Space,
    Punct,
}

fn char_class(c: char) -> CharClass {
    if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else if c.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Punct
    }
}

/// Byte range of the word (or contiguous punctuation/whitespace run) around `offset`, for
/// double-click selection.
pub fn word_range_at(value: &str, offset: usize) -> Range<usize> {
    if value.is_empty() {
        return 0..0;
    }
    let offset = value.floor_char_boundary(offset.min(value.len()));
    let pivot = if offset < value.len() {
        offset
    } else {
        previous_grapheme(value, offset)
    };
    let Some(first_char) = value[pivot..].chars().next() else {
        return pivot..pivot;
    };
    let class = char_class(first_char);
    let mut start = pivot;
    for (idx, ch) in value[..pivot].char_indices().rev() {
        if char_class(ch) != class {
            break;
        }
        start = idx;
    }
    let mut end = pivot;
    for (idx, ch) in value[pivot..].char_indices() {
        if char_class(ch) != class {
            break;
        }
        end = pivot + idx + ch.len_utf8();
    }
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Modifiers;
    use thornyui::{FontWeight, TextStyle, TextSystem};

    #[test]
    fn grapheme_and_word_boundaries_work() {
        let value = "ae\u{301}b";
        assert_eq!(next_grapheme(value, 1), 4);
        assert_eq!(previous_grapheme(value, 4), 1);

        let words = "hello  big world";
        assert_eq!(previous_word(words, words.len()), 11);
        assert_eq!(previous_word(words, 11), 7);
        assert_eq!(next_word(words, 0), 5);
        assert_eq!(next_word(words, 5), 10);
        assert_eq!(word_range_at("hello, world!", 1), 0..5);
        assert_eq!(word_range_at("hello, world!", 8), 7..12);
    }

    #[test]
    fn selection_copy_cut_undo_and_redo() {
        let mut text = TextSystem::bundled_only();
        let style = TextStyle::multiline(14.0, FontWeight::NORMAL);
        let mut state = EditState::default();
        let mut value = String::from("hello world");
        let now = Instant::now();
        let layout = text.layout_text(&value, &style, None, 1.0);

        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        let mut ctrl_a = KeyEvent::press(Key::Character("a".into()), Some("a"));
        ctrl_a.modifiers = ctrl;
        assert_eq!(
            handle_key(&value, &mut state, &layout, &ctrl_a, true, false, 1, now),
            EditAction::Moved
        );
        assert_eq!(state.selection.range(), 0..value.len());

        let mut ctrl_c = KeyEvent::press(Key::Character("c".into()), Some("c"));
        ctrl_c.modifiers = ctrl;
        assert_eq!(
            handle_key(&value, &mut state, &layout, &ctrl_c, true, false, 1, now),
            EditAction::Copy("hello world".to_owned())
        );

        // Replace selection by typing
        value = state.insert_text(&value, "hi", now, false);
        assert_eq!(value, "hi");

        // Undo restores "hello world"
        let layout = text.layout_text(&value, &style, None, 1.0);
        let mut ctrl_z = KeyEvent::press(Key::Character("z".into()), Some("z"));
        ctrl_z.modifiers = ctrl;
        let undone = handle_key(&value, &mut state, &layout, &ctrl_z, true, false, 1, now);
        assert_eq!(undone, EditAction::Edited("hello world".to_owned()));
        value = "hello world".to_owned();

        // Redo restores "hi"
        let layout = text.layout_text(&value, &style, None, 1.0);
        let mut ctrl_y = KeyEvent::press(Key::Character("y".into()), Some("y"));
        ctrl_y.modifiers = ctrl;
        let redone = handle_key(&value, &mut state, &layout, &ctrl_y, true, false, 1, now);
        assert_eq!(redone, EditAction::Edited("hi".to_owned()));
    }

    #[test]
    fn undo_steps_store_only_what_changed() {
        let mut state = EditState::default();
        let now = Instant::now();
        let mut value = "x".repeat(100_000);
        state.selection = Selection::caret(value.len(), Affinity::After);
        state.initialized = true;
        for (index, typed) in ["a", "b", "c"].into_iter().enumerate() {
            let at = now + Duration::from_millis(u64::try_from(index).expect("small") * 100);
            value = state.insert_text(&value, typed, at, true);
        }
        assert!(value.ends_with("abc"));
        assert_eq!(
            state.history.undo.len(),
            1,
            "typing coalesces into one step"
        );
        assert!(state.history.bytes < 16, "{} bytes", state.history.bytes);
        let undone = state.apply_undo(&value).expect("a step to undo");
        assert_eq!(undone.len(), 100_000);
        let redone = state.apply_redo(&undone).expect("a step to redo");
        assert_eq!(redone, value);
        assert_eq!(
            state.apply_undo("changed elsewhere"),
            None,
            "a stale history is dropped"
        );
        assert!(state.history.undo.is_empty());
    }

    #[test]
    fn shortcuts_work_on_non_latin_layouts() {
        let mut text = TextSystem::bundled_only();
        let style = TextStyle::multiline(14.0, FontWeight::NORMAL);
        let mut state = EditState::default();
        let value = String::from("привет");
        let layout = text.layout_text(&value, &style, None, 1.0);
        // Ctrl with the key that types "ф" on a Russian layout, where "a" is on a US one.
        let mut select_all = KeyEvent::press(Key::Character("ф".into()), Some("ф"));
        select_all.modifiers.control = true;
        select_all.code = Some(crate::event::KeyCode(30));
        assert_eq!(
            handle_key(
                &value,
                &mut state,
                &layout,
                &select_all,
                true,
                false,
                1,
                Instant::now()
            ),
            EditAction::Moved
        );
        assert_eq!(state.selection.range(), 0..value.len());
    }

    #[test]
    fn edit_state_caret_blinks_resets_and_stops_at_timeout() {
        let t0 = Instant::now();
        let blink =
            CursorBlink::new(Duration::from_millis(600)).with_timeout(Some(Duration::from_secs(2)));
        let mut state = EditState::default();
        state.reset_blink(t0);

        assert!(state.caret_visible(t0, blink));
        assert!(state.caret_visible(t0 + Duration::from_millis(299), blink));
        assert_eq!(
            state.next_blink_at(t0 + Duration::from_millis(100), blink),
            Some(t0 + Duration::from_millis(300))
        );
        assert!(!state.caret_visible(t0 + Duration::from_millis(300), blink));
        assert!(!state.caret_visible(t0 + Duration::from_millis(599), blink));
        assert!(state.caret_visible(t0 + Duration::from_millis(600), blink));

        // Typing during the hidden half resets the caret solidly on.
        let _ = state.insert_text("", "a", t0 + Duration::from_millis(450), true);
        assert!(state.caret_visible(t0 + Duration::from_millis(450), blink));
        assert!(state.caret_visible(t0 + Duration::from_millis(700), blink));
        assert!(!state.caret_visible(t0 + Duration::from_millis(750), blink));

        // Past idle timeout the caret stays steadily visible and stops scheduling wakeups.
        let after_timeout = t0 + Duration::from_millis(2500);
        assert!(state.caret_visible(after_timeout, blink));
        assert_eq!(state.next_blink_at(after_timeout, blink), None);

        // Disabled blinking stays steadily visible with no wakeups.
        assert!(state.caret_visible(t0 + Duration::from_millis(750), CursorBlink::disabled()));
        assert_eq!(
            state.next_blink_at(t0 + Duration::from_millis(450), CursorBlink::disabled()),
            None
        );
    }
}
