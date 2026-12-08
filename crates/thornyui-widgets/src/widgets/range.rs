//! Controls that show or pick a value in a range: [`Slider`], [`ProgressBar`] and [`Spinner`].
use super::{PRESS_MOTION, faded, levels};
use crate::{
    event::{Event, Key, PointerButton},
    ui::{Axis, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use std::{
    f32::consts::TAU,
    ops::RangeInclusive,
    rc::Rc,
    sync::OnceLock,
    time::{Duration, Instant},
};
use thornyui::{
    Bounds, Quad, Shadow,
    anim::{Easing, Spring, Transition},
    controls::focus_outline,
    geometry::coordinate,
    rgba,
    theme::mix,
};

/// The thickness of a slider's track.
const TRACK: f32 = 4.0;
/// The thickness of a progress bar.
const BAR: f32 = 3.0;
/// How a progress bar's fill glides to each new value.
const PROGRESS_MOTION: Transition = Transition::spring(Spring::SMOOTH);
/// How a slider's thumb glides to a value picked by a click or a key. While dragged, it
/// follows the pointer exactly.
const THUMB_MOTION: Transition = Transition::spring(Spring::from_response(0.22, 0.9));
/// The diameter of a slider's thumb.
const THUMB: f32 = 20.0;
/// How much larger a slider's thumb grows under the pointer and while held.
const THUMB_GROWTH: f32 = 2.0;
/// How long an indeterminate progress bar or a spinner takes for one cycle.
const CYCLE: Duration = Duration::from_millis(1200);
/// How often a busy indicator redraws.
const FRAME: Duration = Duration::from_millis(33);

/// A fixed point in time that busy indicators measure their cycle from, so every indicator in
/// the process moves in step.
fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// How far into its cycle a busy indicator is at `now`, from 0 to 1.
fn phase(now: Instant) -> f32 {
    let elapsed = now.saturating_duration_since(epoch()).as_secs_f32();
    (elapsed / CYCLE.as_secs_f32()).fract()
}

/// Whether a slider's thumb is held, and whether it has moved since it was pressed, kept across
/// rebuilds while the press lasts.
#[derive(Default)]
struct Dragging {
    held: bool,
    moved: bool,
}

/// A horizontal slider that picks a number in a range by dragging, clicking or the arrow keys.
pub struct Slider<M> {
    value: f32,
    range: RangeInclusive<f32>,
    step: f32,
    on_change: Option<Rc<dyn Fn(f32) -> M>>,
}

/// A disabled slider showing `value` in `range`; give it a message with
/// [`Slider::on_change`]. A range that is empty or not finite becomes 0 to 1.
pub fn slider<M>(range: RangeInclusive<f32>, value: f32) -> Slider<M> {
    let (start, end) = (*range.start(), *range.end());
    let range = if start.is_finite() && end.is_finite() && start < end {
        range
    } else {
        0.0..=1.0
    };
    Slider {
        value: value.clamp(*range.start(), *range.end()),
        step: (range.end() - range.start()) / 100.0,
        range,
        on_change: None,
    }
}

impl<M> Slider<M> {
    /// The message for the new value whenever the user moves the slider, which enables it.
    #[must_use]
    pub fn on_change(mut self, message: impl Fn(f32) -> M + 'static) -> Self {
        self.on_change = Some(Rc::new(message));
        self
    }

    /// Snaps the value to multiples of `step` from the start of the range; arrow keys move one
    /// step. Steps that are not finite and positive are ignored.
    #[must_use]
    pub fn step(mut self, step: f32) -> Self {
        if step.is_finite() && step > 0.0 {
            self.step = step;
        }
        self
    }

    /// The value `fraction` of the way along the range, snapped to the step.
    fn value_at(&self, fraction: f32) -> f32 {
        let (start, end) = (*self.range.start(), *self.range.end());
        let raw = start + (end - start) * fraction.clamp(0.0, 1.0);
        let snapped = start + ((raw - start) / self.step).round() * self.step;
        snapped.clamp(start, end)
    }

    /// How far along the range the value is, from 0 to 1.
    fn fraction(&self) -> f32 {
        let (start, end) = (*self.range.start(), *self.range.end());
        ((self.value - start) / (end - start)).clamp(0.0, 1.0)
    }

    /// The fraction of the track under `x`, in a slider at `bounds` laid out in the theme's
    /// direction.
    fn fraction_at(bounds: Bounds, x: f32, rtl: bool) -> f32 {
        let usable = (bounds.width - THUMB).max(1.0);
        let along = ((x - bounds.x - THUMB / 2.0) / usable).clamp(0.0, 1.0);
        if rtl { 1.0 - along } else { along }
    }

    fn change(&mut self, cx: &mut EventCx<'_, M>, value: f32)
    where
        M: 'static,
    {
        if (value - self.value).abs() > f32::EPSILON
            && let Some(on_change) = &self.on_change
        {
            self.value = value;
            cx.emit(on_change(value));
            cx.request_paint();
        }
    }
}

impl<M: 'static> Widget<M> for Slider<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        Size::new(
            200.0_f32.clamp(THUMB * 2.0, available.width.max(THUMB * 2.0)),
            coordinate(cx.theme().control_height()),
        )
    }

    fn flex(&self, axis: Axis) -> f32 {
        if axis == Axis::Horizontal { 1.0 } else { 0.0 }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let bounds = cx.bounds();
        let enabled = self.on_change.is_some();
        let rtl = theme.direction.is_rtl();
        let (dragging, moved) = cx
            .state::<Dragging>()
            .map_or((false, false), |drag| (drag.held, drag.moved));
        // A press glides the thumb to where it landed; from the first move it follows exactly.
        let motion = if moved {
            Transition::Instant
        } else {
            THUMB_MOTION
        };
        let fraction = cx
            .animate("value", self.fraction(), &motion)
            .clamp(0.0, 1.0);
        let usable = (bounds.width - THUMB).max(0.0);
        let along = fraction * usable;
        let center_y = (bounds.y + bounds.height / 2.0).round();
        let track = Bounds::new(
            bounds.x + THUMB / 2.0,
            center_y - TRACK / 2.0,
            usable,
            TRACK,
        );
        let thumb_x = if rtl {
            bounds.right() - THUMB - along
        } else {
            bounds.x + along
        };
        let filled = if rtl {
            Bounds::new(thumb_x + THUMB / 2.0, track.y, along, TRACK)
        } else {
            Bounds::new(track.x, track.y, along, TRACK)
        };
        let (track_fill, accent) = if enabled {
            (theme.control_fill, theme.accent)
        } else {
            (theme.disabled_fill, faded(theme.accent, 0.4))
        };
        cx.scene()
            .quad(Quad::filled(track, track_fill).rounded(TRACK / 2.0));
        cx.scene()
            .quad(Quad::filled(filled, accent).rounded(TRACK / 2.0));
        let levels = if enabled {
            levels(cx)
        } else {
            thornyui::controls::Levels::default()
        };
        let held = cx.animate(
            "held",
            f32::from(u8::from(enabled && dragging)),
            &PRESS_MOTION,
        );
        let side = THUMB + THUMB_GROWTH * levels.hover.max(held);
        let center_x = thumb_x + THUMB / 2.0;
        let thumb = Bounds::new(center_x - side / 2.0, center_y - side / 2.0, side, side);
        if held > 0.0 {
            let spread = 5.0 * held;
            cx.scene().quad(
                Quad::filled(
                    thumb.inset(-spread, -spread),
                    faded(theme.accent, 0.25 * held),
                )
                .rounded(side / 2.0 + spread),
            );
        }
        let knob = if enabled {
            theme.knob
        } else {
            theme.knob_disabled
        };
        if enabled {
            cx.scene().shadow(Shadow {
                bounds: Bounds::new(thumb.x, thumb.y + 1.0, side, side),
                corner_radius: side / 2.0,
                blur: 4.0,
                color: rgba(0x0000_0059),
                hollow: false,
            });
        }
        cx.scene().quad(
            Quad::filled(thumb, knob)
                .gradient(mix(knob, rgba(0x0000_00ff), 0.08), 90.0)
                .border(1.0, theme.control_border)
                .rounded(side / 2.0),
        );
        if enabled && cx.focus_visible() {
            focus_outline(cx.scene(), thumb, side / 2.0, theme);
        }
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        if self.on_change.is_none() {
            return Status::Ignored;
        }
        let rtl = cx.theme().direction.is_rtl();
        match event {
            Event::PointerPressed {
                x,
                button: PointerButton::Left,
                ..
            } => {
                cx.request_focus();
                *cx.state_mut::<Dragging>() = Dragging {
                    held: true,
                    moved: false,
                };
                let value = self.value_at(Self::fraction_at(cx.bounds(), *x, rtl));
                self.change(cx, value);
                cx.request_paint();
                Status::Handled
            }
            Event::PointerMoved { x, .. }
                if cx.state::<Dragging>().is_some_and(|drag| drag.held) =>
            {
                cx.state_mut::<Dragging>().moved = true;
                let value = self.value_at(Self::fraction_at(cx.bounds(), *x, rtl));
                self.change(cx, value);
                Status::Handled
            }
            Event::PointerReleased {
                button: PointerButton::Left,
                ..
            }
            | Event::PointerCancelled => {
                *cx.state_mut::<Dragging>() = Dragging::default();
                cx.request_paint();
                Status::Handled
            }
            Event::Key(key) if key.pressed => {
                let (start, end) = (*self.range.start(), *self.range.end());
                let page = (end - start) / 10.0;
                let forward = if rtl { -1.0 } else { 1.0 };
                let value = match key.key {
                    Key::ArrowRight => self.value + self.step * forward,
                    Key::ArrowLeft => self.value - self.step * forward,
                    Key::ArrowUp => self.value + self.step,
                    Key::ArrowDown => self.value - self.step,
                    Key::PageUp => self.value + page,
                    Key::PageDown => self.value - page,
                    Key::Home => start,
                    Key::End => end,
                    _ => return Status::Ignored,
                };
                let value = value.clamp(start, end);
                self.change(cx, value);
                Status::Handled
            }
            _ => Status::Ignored,
        }
    }

    fn interactive(&self) -> bool {
        self.on_change.is_some()
    }

    fn focusable(&self) -> bool {
        self.on_change.is_some()
    }

    fn kind(&self) -> &'static str {
        "slider"
    }
}

/// A bar that fills as work progresses, or sweeps back and forth while the amount is unknown.
pub struct ProgressBar {
    value: Option<f32>,
}

/// A progress bar `value` of the way full, from 0 to 1, or sweeping while `value` is `None`.
pub fn progress_bar(value: Option<f32>) -> ProgressBar {
    ProgressBar {
        value: value.map(|value| {
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                0.0
            }
        }),
    }
}

impl<M> Widget<M> for ProgressBar {
    fn measure(&mut self, _: &mut LayoutCx<'_>, available: Size) -> Size {
        Size::new(available.width.min(200.0), BAR)
    }

    fn flex(&self, axis: Axis) -> f32 {
        if axis == Axis::Horizontal { 1.0 } else { 0.0 }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let bounds = cx.bounds();
        let track = Bounds::new(
            bounds.x,
            (bounds.y + (bounds.height - BAR) / 2.0).round(),
            bounds.width,
            BAR,
        );
        cx.scene()
            .quad(Quad::filled(track, theme.control_fill).rounded(BAR));
        let (start, length) = if let Some(value) = self.value {
            (
                0.0,
                cx.animate("value", value, &PROGRESS_MOTION).clamp(0.0, 1.0),
            )
        } else {
            cx.request_repaint_at(cx.now() + FRAME);
            // A third of the track sweeping from beyond the start to beyond the end, easing in
            // and out of each pass.
            let at = Easing::EASE_IN_OUT.apply(phase(cx.now())) * 1.6 - 0.3;
            (at.max(0.0), (at + 0.3).min(1.0) - at.max(0.0))
        };
        let (start, width) = (start * track.width, (length * track.width).max(0.0));
        let x = if theme.direction.is_rtl() {
            track.right() - start - width
        } else {
            track.x + start
        };
        if width > 0.0 {
            cx.scene().push_rounded_clip(track, BAR);
            cx.scene()
                .quad(Quad::filled(Bounds::new(x, track.y, width, BAR), theme.accent).rounded(BAR));
            cx.scene().pop_clip();
        }
    }

    fn kind(&self) -> &'static str {
        "progress"
    }
}

/// A ring of dots in the text color that chases itself while something is busy.
pub struct Spinner {
    size: f32,
}

/// A busy spinner `size` logical pixels across.
pub fn spinner(size: f32) -> Spinner {
    Spinner {
        size: if size.is_finite() {
            size.max(8.0)
        } else {
            24.0
        },
    }
}

/// How many dots a spinner draws.
const DOTS: u16 = 8;

impl<M> Widget<M> for Spinner {
    fn measure(&mut self, _: &mut LayoutCx<'_>, available: Size) -> Size {
        let side = self.size.min(available.width).min(available.height);
        Size::new(side, side)
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let bounds = cx.bounds();
        let side = bounds.width.min(bounds.height);
        let dot = side / 5.0;
        let radius = (side - dot) / 2.0;
        let center = (
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        );
        cx.request_repaint_at(cx.now() + FRAME);
        let lead = phase(cx.now()) * f32::from(DOTS);
        for index in 0..DOTS {
            let angle = f32::from(index) / f32::from(DOTS) * TAU;
            // Dots fade with their distance behind the leading one.
            let behind = (lead - f32::from(index)).rem_euclid(f32::from(DOTS));
            let mut color = theme.text_primary;
            color.alpha *= 1.0 - behind / f32::from(DOTS) * 0.85;
            let x = center.0 + radius * angle.sin() - dot / 2.0;
            let y = center.1 - radius * angle.cos() - dot / 2.0;
            cx.scene()
                .quad(Quad::filled(Bounds::new(x, y, dot, dot), color).rounded(dot / 2.0));
        }
    }

    fn kind(&self) -> &'static str {
        "spinner"
    }
}

#[cfg(test)]
mod tests {
    use super::slider;

    #[test]
    fn sliders_snap_to_their_step_inside_their_range() {
        let slider = slider::<()>(0.0..=10.0, 3.3).step(0.5);
        assert!((slider.value_at(0.33) - 3.5).abs() < 1e-5);
        assert!((slider.value_at(2.0) - 10.0).abs() < 1e-5);
        assert!((slider.value_at(-1.0)).abs() < 1e-5);
        assert!((slider.fraction() - 0.33).abs() < 1e-5);
        let broken = super::slider::<()>(5.0..=5.0, 9.0);
        assert!(
            (broken.value - 1.0).abs() < 1e-5,
            "an empty range becomes 0 to 1"
        );
    }
}
