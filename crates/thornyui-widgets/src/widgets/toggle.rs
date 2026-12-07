//! Controls that switch something on or off: [`Checkbox`], [`Radio`] and [`Switch`].
//!
//! Each activates on a primary click released over it and on Space or Enter while focused, and
//! is disabled until it has a message to send.
use super::{HOVER_FADE, TOGGLE_MOTION, TextAlign, draw_line, faded};
use crate::{
    event::{Event, Key, PointerButton},
    ui::{EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use std::rc::Rc;
use thornyui::{
    Bounds, Glyph, Quad, Rgba, anim::lerp, controls, geometry::coordinate, text::FontWeight,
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

/// The hover and focus overlay over a mark, the overlay fading in and out.
fn paint_state(cx: &mut PaintCx<'_>, mark: Bounds, radius: f32, enabled: bool) {
    if !enabled {
        return;
    }
    let theme = cx.theme();
    let state = cx.control_state();
    let shown = state.hovered || state.selected;
    let overlay = cx.animate("hover", f32::from(u8::from(shown)), &HOVER_FADE);
    let pressed = cx.animate("press", f32::from(u8::from(state.selected)), &HOVER_FADE);
    if overlay > 0.0 {
        let color = faded(lerp(theme.hover, theme.selected, pressed), overlay);
        cx.scene()
            .quad(Quad::filled(mark.inset(-4.0, -4.0), color).rounded(radius + 4.0));
    }
    if state.focused {
        cx.scene().quad(
            Quad::filled(mark.inset(-3.0, -3.0), Rgba::TRANSPARENT)
                .rounded(radius + 3.0)
                .border(2.0, theme.focus),
        );
    }
}

/// How far a toggle is between off (0) and on (1), springing to each new state.
fn toggle_level(cx: &mut PaintCx<'_>, on: bool) -> f32 {
    cx.animate("on", f32::from(u8::from(on)), &TOGGLE_MOTION)
}

/// An unchecked mark: the control fill with an outline.
fn empty_mark(cx: &mut PaintCx<'_>, mark: Bounds, radius: f32, alpha: f32, level: f32) {
    let theme = cx.theme();
    let border = faded(theme.text_secondary, alpha * (1.0 - level));
    cx.scene().quad(
        Quad::filled(mark, faded(theme.control_fill, 1.0 - level))
            .rounded(radius)
            .border(1.5, border),
    );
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
        let level = toggle_level(cx, self.checked).clamp(0.0, 1.0);
        if level < 1.0 {
            empty_mark(cx, mark, 4.0, alpha, level);
        }
        if level > 0.0 {
            let fill = faded(theme.accent, alpha * level);
            cx.scene().quad(Quad::filled(mark, fill).rounded(4.0));
            let tick = faded(theme.on_accent, alpha * level);
            let (scene, glyphs) = cx.scene_and_glyphs();
            controls::glyph(scene, glyphs, Glyph::Check, mark, 14, tick);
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
        let level = toggle_level(cx, self.selected);
        let shown = level.clamp(0.0, 1.0);
        if shown < 1.0 {
            empty_mark(cx, mark, MARK / 2.0, alpha, shown);
        }
        if shown > 0.0 {
            let fill = faded(theme.accent, alpha * shown);
            cx.scene()
                .quad(Quad::filled(mark, fill).rounded(MARK / 2.0));
            // The dot grows into place, overshooting a little on the spring.
            let inset = 9.0 - 4.0 * level;
            let dot = faded(theme.on_accent, alpha * shown);
            cx.scene()
                .quad(Quad::filled(mark.inset(inset, inset), dot).rounded(MARK / 2.0));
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
        let level = toggle_level(cx, self.on);
        let shown = level.clamp(0.0, 1.0);
        // The knob sits at the end edge when on, which is the left in right-to-left text.
        let travel = TRACK.width - 2.0 * inset - KNOB;
        let knob_x = if theme.direction.is_rtl() {
            track.right() - inset - KNOB - travel * level
        } else {
            track.x + inset + travel * level
        };
        let knob = Bounds::new(knob_x, track.y + inset, KNOB, KNOB);
        let fill = faded(lerp(theme.control_fill, theme.accent, shown), alpha);
        let knob_color = faded(lerp(theme.text_secondary, theme.on_accent, shown), alpha);
        let mut quad = Quad::filled(track, fill).rounded(TRACK.height / 2.0);
        if shown < 1.0 {
            quad = quad.border(1.5, faded(knob_color, 1.0 - shown));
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
