//! Indicators of work under way: [`ProgressBar`] and [`Spinner`].
use crate::ui::{Axis, LayoutCx, PaintCx, Size, Widget};
use std::{
    f32::consts::TAU,
    sync::OnceLock,
    time::{Duration, Instant},
};
use thornyui::{
    Bounds, Quad,
    anim::{Easing, Spring, Transition},
};

/// The thickness of a progress bar.
const BAR: f32 = 3.0;
/// How a progress bar's fill glides to each new value.
const PROGRESS_MOTION: Transition = Transition::spring(Spring::SMOOTH);
/// How long an indeterminate progress bar or a spinner takes for one cycle.
const CYCLE: Duration = Duration::from_millis(1200);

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
        // The fill starts where the track is drawn.
        let track = cx.scene().aligned(track, BAR);
        let mut moves = true;
        let (start, length) = if let Some(value) = self.value {
            let shown = cx.animate("value", value, &PROGRESS_MOTION).clamp(0.0, 1.0);
            moves = (shown - value).abs() > f32::EPSILON;
            (0.0, shown)
        } else {
            cx.request_frame();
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
            let bar = Bounds::new(x, track.y, width, track.height);
            let bar = Quad::filled(bar, theme.accent).rounded(BAR);
            let scene = cx.scene();
            scene.push_rounded_clip(track, BAR);
            scene.gliding(moves, |scene| scene.quad(bar));
            scene.pop_clip();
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
        cx.request_frame();
        let lead = phase(cx.now()) * f32::from(DOTS);
        for index in 0..DOTS {
            let angle = f32::from(index) / f32::from(DOTS) * TAU;
            // Dots fade with their distance behind the leading one.
            let behind = (lead - f32::from(index)).rem_euclid(f32::from(DOTS));
            let mut color = theme.text_primary;
            color.alpha *= 1.0 - behind / f32::from(DOTS) * 0.85;
            let x = center.0 + radius * angle.sin() - dot / 2.0;
            let y = center.1 - radius * angle.cos() - dot / 2.0;
            let dot = Quad::filled(Bounds::new(x, y, dot, dot), color).rounded(dot / 2.0);
            // Whole pixels would pull the ring out of round.
            cx.scene().gliding(true, |scene| scene.quad(dot));
        }
    }

    fn kind(&self) -> &'static str {
        "spinner"
    }
}
