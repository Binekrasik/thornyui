//! Controls that switch something on or off: [`Checkbox`], [`Radio`], [`Switch`] and
//! [`Disclosure`].
//!
//! Each activates on a primary click released over it and on Space or Enter while focused, and
//! is disabled until it has a message to send.
use super::{
    EMPHASIZED, FOCUS_FADE, HOVER_FADE, TOGGLE_MOTION, TextAlign, draw_line, faded, levels,
};
use crate::{
    event::{Event, Key, PointerButton},
    ui::{EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use std::{rc::Rc, time::Duration};
use thornyui::{
    Bounds, Glyph, Quad,
    anim::{Transition, lerp},
    controls::{self, Levels},
    geometry::coordinate,
    text::FontWeight,
    theme::{CONTROL_RADIUS, TEXT_CONTROL, Theme},
};

/// The side of a checkbox or radio mark, in logical pixels.
const MARK: f32 = 20.0;
/// The space between a mark and its label.
const GAP: f32 = 10.0;
/// The track of a switch.
const TRACK: Size = Size::new(40.0, 20.0);
/// The knob of a switch, inside its track.
const KNOB: f32 = 14.0;
/// How much wider a held switch's knob grows, leaning toward where it would go.
const KNOB_STRETCH: f32 = 4.0;
/// How far the pointer moves along a held switch before its knob follows it.
const DRAG_SLOP: f32 = 3.0;
/// The diameter of a chosen radio's dot.
const DOT: f32 = 10.0;
/// How a checkbox's tick draws itself in and wipes itself out.
const TICK_MOTION: Transition = Transition::timed(Duration::from_millis(300), EMPHASIZED);
/// The side of a disclosure's chevron.
const CHEVRON: f32 = 20.0;
/// The space between a disclosure's label and its chevron.
const CHEVRON_GAP: f32 = 3.0;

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
            .measure(label, theme.text(TEXT_CONTROL), FontWeight::MEDIUM)
            .ceil()
    };
    Size::new(
        (mark.width + text).min(available.width),
        coordinate(theme.line_height(TEXT_CONTROL) + 8).max(mark.height),
    )
}

/// Where a mark of `size` sits at the start of `bounds`, and where its label goes.
fn layout(cx: &PaintCx<'_>, bounds: Bounds, size: Size) -> (Bounds, Bounds) {
    let rtl = cx.theme().direction.is_rtl();
    let y = (bounds.y + (bounds.height - size.height) / 2.0).round();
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

/// The label after the mark, muted when disabled.
fn paint_label(cx: &mut PaintCx<'_>, bounds: Bounds, label: &str, enabled: bool) {
    let theme = cx.theme();
    let color = if enabled {
        theme.text_primary
    } else {
        theme.text_muted
    };
    draw_line(
        cx,
        bounds,
        label,
        TEXT_CONTROL,
        FontWeight::MEDIUM,
        color,
        TextAlign::Start,
    );
}

/// How far a toggle is between off (0) and on (1), easing out to each new state.
fn toggle_level(cx: &mut PaintCx<'_>, on: bool) -> f32 {
    cx.animate("on", f32::from(u8::from(on)), &TOGGLE_MOTION)
}

/// Hover and press for an enabled toggle; none for a disabled one.
fn toggle_levels(cx: &mut PaintCx<'_>, enabled: bool) -> Levels {
    if enabled {
        levels(cx)
    } else {
        Levels::default()
    }
}

/// A solid accent fill, `level` of the way faded in, brightened by hover and darkened by a
/// press.
fn accent_fill(theme: &Theme, shape: Bounds, radius: f32, level: f32, levels: Levels) -> Quad {
    let fill = controls::lit_fill(theme.accent, levels);
    Quad::filled(shape, faded(fill, level)).rounded(radius)
}

/// The resting mark of a checkbox or radio, or the track of a switch: the control fill,
/// brightening with `levels`, or a faint outlined tile while disabled.
fn empty_mark(cx: &mut PaintCx<'_>, mark: Bounds, radius: f32, enabled: bool, levels: Levels) {
    let theme = cx.theme();
    if enabled {
        cx.scene()
            .quad(Quad::filled(mark, theme.control_fill).rounded(radius));
        controls::highlight(cx.scene(), mark, theme, radius, levels);
    } else {
        cx.scene().quad(
            Quad::filled(mark, theme.disabled_fill)
                .border(1.0, theme.control_border)
                .rounded(radius),
        );
    }
}

/// A box that is checked or not, with a label.
///
/// Checking it fills the box with the accent and draws the tick in, stroke first; unchecking
/// wipes the tick out again.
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
        let radius = coordinate(CONTROL_RADIUS);
        let levels = toggle_levels(cx, enabled);
        let shown = toggle_level(cx, self.checked).clamp(0.0, 1.0);
        let drawn = cx.animate("tick", f32::from(u8::from(self.checked)), &TICK_MOTION);
        let alpha = if enabled { 1.0 } else { 0.4 };
        if shown < 1.0 {
            empty_mark(cx, mark, radius, enabled, levels);
        }
        if shown > 0.0 {
            cx.scene()
                .quad(accent_fill(theme, mark, radius, shown * alpha, levels));
        }
        if drawn > 0.0 {
            // The tick's stroke runs left to right, so revealing it from the left draws it.
            let reveal = Bounds::new(mark.x, mark.y, mark.width * drawn.min(1.0), mark.height);
            let tick = faded(theme.on_accent, alpha);
            cx.scene().push_clip(reveal);
            let (scene, glyphs) = cx.scene_and_glyphs();
            controls::glyph(scene, glyphs, Glyph::Check, mark, 20, tick);
            cx.scene().pop_clip();
        }
        paint_label(cx, label, &self.label, enabled);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let Some(on_toggle) = &self.on_toggle else {
            return Status::Ignored;
        };
        if activated(cx, event) {
            cx.emit(on_toggle(!self.checked));
            cx.request_paint();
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
///
/// Choosing it fills the circle with the accent and grows a dot into its middle.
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
        let levels = toggle_levels(cx, enabled);
        let round = MARK / 2.0;
        let alpha = if enabled { 1.0 } else { 0.4 };
        let level = toggle_level(cx, self.selected);
        let shown = level.clamp(0.0, 1.0);
        if shown < 1.0 {
            empty_mark(cx, mark, round, enabled, levels);
        }
        if shown > 0.0 {
            cx.scene()
                .quad(accent_fill(theme, mark, round, shown * alpha, levels));
            // The dot grows into place.
            let scene = cx.scene();
            let grown = scene.inset(mark, round, (MARK - DOT) / 2.0);
            let short = grown.width * (1.0 - level.max(0.0)) / 2.0;
            let color = faded(theme.on_accent, alpha * shown);
            let dot = Quad::filled(grown.inset(short, short), color).rounded(round);
            scene.gliding(level < 1.0, |scene| scene.quad(dot));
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
            cx.request_paint();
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
///
/// A click flips it, and its knob slides across the track, stretching toward the other end
/// while it is held. The knob can also be dragged: it follows the pointer, and letting go past
/// the middle of the track flips the switch.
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

/// A press on a switch, kept across rebuilds while it lasts.
#[derive(Default)]
struct SwitchDrag {
    held: bool,
    /// Where the press started along the x axis.
    start_x: f32,
    /// The switch's level, 0 off and 1 on, when the press started.
    from: f32,
    /// Whether the pointer has moved far enough for the knob to follow it.
    dragged: bool,
    /// Where the knob is while dragged, from 0 off to 1 on.
    level: f32,
}

/// How far a held, stretched knob travels from off to on.
const HELD_TRAVEL: f32 = TRACK.width - (TRACK.height - KNOB) - KNOB - KNOB_STRETCH;

impl<M: 'static> Widget<M> for Switch<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        labeled(cx, &self.label, TRACK, available)
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let enabled = self.on_toggle.is_some();
        let (track, label) = layout(cx, cx.bounds(), TRACK);
        let theme = cx.theme();
        let round = TRACK.height / 2.0;
        let levels = toggle_levels(cx, enabled);
        let drag = cx.state::<SwitchDrag>();
        let held = enabled && drag.is_some_and(|drag| drag.held);
        let dragged = drag.filter(|drag| drag.held && drag.dragged);
        // A dragged knob follows the pointer exactly, and slides on from there when let go.
        let level = match dragged {
            Some(drag) => cx.animate("on", drag.level, &Transition::Instant),
            None => toggle_level(cx, self.on),
        };
        let stretch = cx.animate("stretch", f32::from(u8::from(held)), &HOVER_FADE);
        let shown = level.clamp(0.0, 1.0);
        let inset = (TRACK.height - KNOB) / 2.0;
        if shown < 1.0 {
            empty_mark(cx, track, round, enabled, levels);
        }
        if shown > 0.0 {
            let alpha = if enabled { 1.0 } else { 0.4 };
            cx.scene()
                .quad(accent_fill(theme, track, round, shown * alpha, levels));
        }
        // The knob sits at the end edge when on, which is the left in right-to-left text.
        let room = cx.scene().inset(track, round, inset);
        let width = room.height + cx.scene().line_width(KNOB_STRETCH) * stretch;
        let along = if theme.direction.is_rtl() {
            1.0 - level
        } else {
            level
        };
        let knob = Bounds {
            x: room.x + (room.width - width) * along,
            width,
            ..room
        };
        let color = if enabled {
            lerp(theme.knob_off, theme.knob, shown)
        } else {
            lerp(theme.knob_disabled, faded(theme.knob, 0.6), shown)
        };
        let knob = Quad::filled(knob, color).rounded(room.height / 2.0);
        let rests = |at: f32| at <= 0.0 || at >= 1.0;
        let moves = !(rests(level) && rests(stretch));
        cx.scene().gliding(moves, |scene| scene.quad(knob));
        paint_label(cx, label, &self.label, enabled);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let Some(on_toggle) = self.on_toggle.clone() else {
            return Status::Ignored;
        };
        let forward = if cx.theme().direction.is_rtl() {
            -1.0
        } else {
            1.0
        };
        match event {
            Event::PointerPressed {
                x,
                button: PointerButton::Left,
                ..
            } => {
                let from = f32::from(u8::from(self.on));
                *cx.state_mut::<SwitchDrag>() = SwitchDrag {
                    held: true,
                    start_x: *x,
                    from,
                    dragged: false,
                    level: from,
                };
                cx.request_paint();
                Status::Handled
            }
            Event::PointerMoved { x, .. }
                if cx.state::<SwitchDrag>().is_some_and(|drag| drag.held) =>
            {
                let drag = cx.state_mut::<SwitchDrag>();
                let moved = (*x - drag.start_x) * forward;
                drag.dragged |= moved.abs() >= DRAG_SLOP;
                if drag.dragged {
                    drag.level = (drag.from + moved / HELD_TRAVEL).clamp(0.0, 1.0);
                    cx.request_paint();
                }
                Status::Handled
            }
            Event::PointerReleased {
                x,
                y,
                button: PointerButton::Left,
            } => {
                let drag = std::mem::take(cx.state_mut::<SwitchDrag>());
                let on = if drag.held && drag.dragged {
                    drag.level >= 0.5
                } else if cx.bounds().contains(*x, *y) {
                    !self.on
                } else {
                    self.on
                };
                if on != self.on {
                    cx.emit(on_toggle(on));
                }
                cx.request_paint();
                Status::Handled
            }
            Event::PointerCancelled => {
                *cx.state_mut::<SwitchDrag>() = SwitchDrag::default();
                cx.request_paint();
                Status::Handled
            }
            _ if activated(cx, event) => {
                cx.emit(on_toggle(!self.on));
                cx.request_paint();
                Status::Handled
            }
            _ => Status::Ignored,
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

/// A muted label with a chevron that shows or hides a section below it, such as advanced
/// details in a dialog.
///
/// The chevron points down while the section is hidden and up while it shows, and slides into
/// its new direction. The application shows the section itself; wrapping it in a
/// [`motion`](super::motion) that collapses lets it fold away smoothly.
pub struct Disclosure<M> {
    label: String,
    expanded: bool,
    on_toggle: Option<Rc<dyn Fn(bool) -> M>>,
}

/// A disabled disclosure labeled `label` showing whether its section is `expanded`; give it a
/// message with [`Disclosure::on_toggle`].
pub fn disclosure<M>(label: impl Into<String>, expanded: bool) -> Disclosure<M> {
    Disclosure {
        label: thornyui::text::single_line(&label.into()),
        expanded,
        on_toggle: None,
    }
}

impl<M> Disclosure<M> {
    /// The message for the new state each time the user opens or closes the section, which
    /// enables it.
    #[must_use]
    pub fn on_toggle(mut self, message: impl Fn(bool) -> M + 'static) -> Self {
        self.on_toggle = Some(Rc::new(message));
        self
    }
}

impl<M: 'static> Widget<M> for Disclosure<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let theme = cx.theme();
        let label = cx
            .text()
            .measure(&self.label, theme.text(TEXT_CONTROL), FontWeight::MEDIUM)
            .ceil();
        Size::new(
            (label + CHEVRON_GAP + CHEVRON + 8.0).min(available.width),
            coordinate(theme.line_height(TEXT_CONTROL) + 8),
        )
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let enabled = self.on_toggle.is_some();
        let theme = cx.theme();
        let bounds = cx.bounds();
        let levels = toggle_levels(cx, enabled);
        let open = cx.animate("open", f32::from(u8::from(self.expanded)), &FOCUS_FADE);
        let color = if enabled {
            lerp(theme.text_muted, theme.text_primary, levels.hover * 0.6)
        } else {
            faded(theme.text_muted, 0.6)
        };
        let content = bounds.inset(4.0, 0.0);
        let label_width = (content.width - CHEVRON_GAP - CHEVRON).max(0.0);
        let (label_x, chevron_x) = if theme.is_rtl() {
            (content.right() - label_width, content.x)
        } else {
            (content.x, content.x + label_width + CHEVRON_GAP)
        };
        draw_line(
            cx,
            Bounds::new(label_x, bounds.y, label_width, bounds.height),
            &self.label,
            TEXT_CONTROL,
            FontWeight::MEDIUM,
            color,
            TextAlign::Start,
        );
        // The chevrons cross-fade, each sliding a little toward the way it points.
        let center_y = bounds.y + (bounds.height - CHEVRON) / 2.0;
        let (scene, glyphs) = cx.scene_and_glyphs();
        for (glyph, weight, shift) in [
            (Glyph::ChevronDown, 1.0 - open, 2.0 * open),
            (Glyph::ChevronUp, open, 2.0 * (open - 1.0)),
        ] {
            if weight > 0.0 {
                let at = Bounds::new(chevron_x, center_y + shift, CHEVRON, CHEVRON);
                controls::glyph(scene, glyphs, glyph, at, 20, faded(color, weight));
            }
        }
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let Some(on_toggle) = &self.on_toggle else {
            return Status::Ignored;
        };
        if activated(cx, event) {
            cx.emit(on_toggle(!self.expanded));
            cx.request_paint();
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
        "disclosure"
    }
}
