//! Controls that switch something on or off: [`Checkbox`], [`Radio`] and [`Switch`].
//!
//! Each activates on a primary click released over it and on Space or Enter while focused, and
//! is disabled until it has a message to send.
use super::{TextAlign, draw_line};
use crate::{
    event::{Event, Key, PointerButton},
    ui::{EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use std::rc::Rc;
use thornyui::{
    Bounds, Glyph, Quad, Rgba, controls, geometry::coordinate, text::FontWeight,
    theme::TEXT_CONTROL,
};

/// The side of a checkbox or radio mark, in logical pixels.
const MARK: f32 = 18.0;
/// The space between a mark and its label.
const GAP: f32 = 8.0;
/// The track of a switch.
const TRACK: Size = Size::new(40.0, 20.0);
/// The knob of a switch, inside its track.
const KNOB: f32 = 14.0;

/// Whether `event` activates a toggle: a primary release over it, or Space or Enter.
fn activated<M>(cx: &EventCx<'_, M>, event: &Event) -> bool {
    match event {
        Event::PointerReleased {
            x,
            y,
            button: PointerButton::Left,
        } => cx.bounds().contains(*x, *y),
        Event::Key(key) => {
            key.pressed
                && !key.repeat
                && !key.modifiers.command()
                && matches!(key.key, Key::Enter | Key::Space)
        }
        _ => false,
    }
}

/// Whether `event` is part of activating a toggle without activating it: the press, or a
/// release away from it.
fn consumed(event: &Event) -> bool {
    matches!(
        event,
        Event::PointerPressed {
            button: PointerButton::Left,
            ..
        } | Event::PointerReleased {
            button: PointerButton::Left,
            ..
        }
    )
}

/// The size of a mark followed by a label.
fn labeled(cx: &mut LayoutCx<'_>, label: &str, mark: Size, available: Size) -> Size {
    let theme = cx.theme();
    let text = if label.is_empty() {
        0.0
    } else {
        GAP + cx
            .text()
            .measure(label, theme.text(TEXT_CONTROL), FontWeight::NORMAL)
            .ceil()
    };
    Size::new(
        (mark.width + text).min(available.width),
        coordinate(theme.control_height()).max(mark.height),
    )
}

/// Where a mark of `size` sits at the start of `bounds`, and where its label goes.
fn layout(cx: &PaintCx<'_>, bounds: Bounds, size: Size) -> (Bounds, Bounds) {
    let rtl = cx.theme().direction.is_rtl();
    let y = bounds.y + (bounds.height - size.height) / 2.0;
    let label_width = (bounds.width - size.width - GAP).max(0.0);
    if rtl {
        (
            Bounds::new(bounds.right() - size.width, y, size.width, size.height),
            Bounds::new(bounds.x, bounds.y, label_width, bounds.height),
        )
    } else {
        (
            Bounds::new(bounds.x, y, size.width, size.height),
            Bounds::new(
                bounds.x + size.width + GAP,
                bounds.y,
                label_width,
                bounds.height,
            ),
        )
    }
}

/// The label after the mark, dimmed when disabled.
fn paint_label(cx: &mut PaintCx<'_>, bounds: Bounds, label: &str, enabled: bool) {
    let theme = cx.theme();
    let mut color = theme.text_primary;
    if !enabled {
        color.alpha *= 0.5;
    }
    draw_line(
        cx,
        bounds,
        label,
        TEXT_CONTROL,
        FontWeight::NORMAL,
        color,
        TextAlign::Start,
    );
}

/// The hover and focus overlay over a mark.
fn paint_state(cx: &mut PaintCx<'_>, mark: Bounds, radius: f32, enabled: bool) {
    if !enabled {
        return;
    }
    let theme = cx.theme();
    let state = cx.control_state();
    if state.hovered || state.selected {
        let overlay = if state.selected {
            theme.selected
        } else {
            theme.hover
        };
        cx.scene()
            .quad(Quad::filled(mark.inset(-4.0, -4.0), overlay).rounded(radius + 4.0));
    }
    if state.focused {
        cx.scene().quad(
            Quad::filled(mark.inset(-3.0, -3.0), Rgba::TRANSPARENT)
                .rounded(radius + 3.0)
                .border(2.0, theme.focus),
        );
    }
}

/// A box that is checked or not, with a label.
pub struct Checkbox<M> {
    label: String,
    checked: bool,
    on_toggle: Option<Rc<dyn Fn(bool) -> M>>,
}

/// A disabled checkbox labeled `label` showing `checked`; give it a message with
/// [`Checkbox::on_toggle`].
pub fn checkbox<M>(label: impl Into<String>, checked: bool) -> Checkbox<M> {
    Checkbox {
        label: thornyui::text::single_line(&label.into()),
        checked,
        on_toggle: None,
    }
}

impl<M> Checkbox<M> {
    /// The message for the new state each time the user toggles it, which enables it.
    #[must_use]
    pub fn on_toggle(mut self, message: impl Fn(bool) -> M + 'static) -> Self {
        self.on_toggle = Some(Rc::new(message));
        self
    }
}

impl<M: 'static> Widget<M> for Checkbox<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        labeled(cx, &self.label, Size::new(MARK, MARK), available)
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let enabled = self.on_toggle.is_some();
        let (mark, label) = layout(cx, cx.bounds(), Size::new(MARK, MARK));
        let theme = cx.theme();
        paint_state(cx, mark, 4.0, enabled);
        let alpha = if enabled { 1.0 } else { 0.5 };
        if self.checked {
            let mut fill = theme.accent;
            fill.alpha *= alpha;
            cx.scene().quad(Quad::filled(mark, fill).rounded(4.0));
            let mut tick = theme.on_accent;
            tick.alpha *= alpha;
            let (scene, glyphs) = cx.scene_and_glyphs();
            controls::glyph(scene, glyphs, Glyph::Check, mark, 14, tick);
        } else {
            let mut border = theme.text_secondary;
            border.alpha *= alpha;
            cx.scene().quad(
                Quad::filled(mark, theme.control_fill)
                    .rounded(4.0)
                    .border(1.5, border),
            );
        }
        paint_label(cx, label, &self.label, enabled);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let Some(on_toggle) = &self.on_toggle else {
            return Status::Ignored;
        };
        if activated(cx, event) {
            cx.emit(on_toggle(!self.checked));
            return Status::Handled;
        }
        if consumed(event) {
            cx.request_paint();
            Status::Handled
        } else {
            Status::Ignored
        }
    }

    fn interactive(&self) -> bool {
        self.on_toggle.is_some()
    }

    fn focusable(&self) -> bool {
        self.on_toggle.is_some()
    }

    fn kind(&self) -> &'static str {
        "checkbox"
    }
}

/// One choice of several, with a label. Show a group of radios for the same setting and mark
/// the chosen one as selected.
pub struct Radio<M> {
    label: String,
    selected: bool,
    on_select: Option<M>,
}

/// A disabled radio labeled `label`, marked when `selected`; give it a message with
/// [`Radio::on_select`].
pub fn radio<M>(label: impl Into<String>, selected: bool) -> Radio<M> {
    Radio {
        label: thornyui::text::single_line(&label.into()),
        selected,
        on_select: None,
    }
}

impl<M> Radio<M> {
    /// The message sent when the user picks this choice, which enables it.
    #[must_use]
    pub fn on_select(mut self, message: M) -> Self {
        self.on_select = Some(message);
        self
    }
}

impl<M: Clone + 'static> Widget<M> for Radio<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        labeled(cx, &self.label, Size::new(MARK, MARK), available)
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let enabled = self.on_select.is_some();
        let (mark, label) = layout(cx, cx.bounds(), Size::new(MARK, MARK));
        let theme = cx.theme();
        paint_state(cx, mark, MARK / 2.0, enabled);
        let alpha = if enabled { 1.0 } else { 0.5 };
        if self.selected {
            let mut fill = theme.accent;
            fill.alpha *= alpha;
            cx.scene()
                .quad(Quad::filled(mark, fill).rounded(MARK / 2.0));
            let mut dot = theme.on_accent;
            dot.alpha *= alpha;
            cx.scene()
                .quad(Quad::filled(mark.inset(5.0, 5.0), dot).rounded(MARK / 2.0));
        } else {
            let mut border = theme.text_secondary;
            border.alpha *= alpha;
            cx.scene().quad(
                Quad::filled(mark, theme.control_fill)
                    .rounded(MARK / 2.0)
                    .border(1.5, border),
            );
        }
        paint_label(cx, label, &self.label, enabled);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let Some(message) = &self.on_select else {
            return Status::Ignored;
        };
        if activated(cx, event) {
            if !self.selected {
                cx.emit(message.clone());
            }
            return Status::Handled;
        }
        if consumed(event) {
            cx.request_paint();
            Status::Handled
        } else {
            Status::Ignored
        }
    }

    fn interactive(&self) -> bool {
        self.on_select.is_some()
    }

    fn focusable(&self) -> bool {
        self.on_select.is_some()
    }

    fn kind(&self) -> &'static str {
        "radio"
    }
}

/// A switch that turns a setting on or off at once, with a label.
pub struct Switch<M> {
    label: String,
    on: bool,
    on_toggle: Option<Rc<dyn Fn(bool) -> M>>,
}

/// A disabled switch labeled `label` showing `on`; give it a message with
/// [`Switch::on_toggle`].
pub fn switch<M>(label: impl Into<String>, on: bool) -> Switch<M> {
    Switch {
        label: thornyui::text::single_line(&label.into()),
        on,
        on_toggle: None,
    }
}

impl<M> Switch<M> {
    /// The message for the new state each time the user flips it, which enables it.
    #[must_use]
    pub fn on_toggle(mut self, message: impl Fn(bool) -> M + 'static) -> Self {
        self.on_toggle = Some(Rc::new(message));
        self
    }
}

impl<M: 'static> Widget<M> for Switch<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        labeled(cx, &self.label, TRACK, available)
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let enabled = self.on_toggle.is_some();
        let (track, label) = layout(cx, cx.bounds(), TRACK);
        let theme = cx.theme();
        paint_state(cx, track, TRACK.height / 2.0, enabled);
        let alpha = if enabled { 1.0 } else { 0.5 };
        let inset = (TRACK.height - KNOB) / 2.0;
        // The knob sits at the end edge when on, which is the left in right-to-left text.
        let at_end = self.on != theme.direction.is_rtl();
        let knob_x = if at_end {
            track.right() - inset - KNOB
        } else {
            track.x + inset
        };
        let knob = Bounds::new(knob_x, track.y + inset, KNOB, KNOB);
        let (mut fill, mut knob_color) = if self.on {
            (theme.accent, theme.on_accent)
        } else {
            (theme.control_fill, theme.text_secondary)
        };
        fill.alpha *= alpha;
        knob_color.alpha *= alpha;
        let mut quad = Quad::filled(track, fill).rounded(TRACK.height / 2.0);
        if !self.on {
            quad = quad.border(1.5, knob_color);
        }
        cx.scene().quad(quad);
        cx.scene()
            .quad(Quad::filled(knob, knob_color).rounded(KNOB / 2.0));
        paint_label(cx, label, &self.label, enabled);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let Some(on_toggle) = &self.on_toggle else {
            return Status::Ignored;
        };
        if activated(cx, event) {
            cx.emit(on_toggle(!self.on));
            return Status::Handled;
        }
        if consumed(event) {
            cx.request_paint();
            Status::Handled
        } else {
            Status::Ignored
        }
    }

    fn interactive(&self) -> bool {
        self.on_toggle.is_some()
    }

    fn focusable(&self) -> bool {
        self.on_toggle.is_some()
    }

    fn kind(&self) -> &'static str {
        "switch"
    }
}
