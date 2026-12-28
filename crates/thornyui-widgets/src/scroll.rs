//! Physics-based scrolling, animated overscroll and overlay scrollbars.
//!
//! All inertial coasting and overscroll spring animations are evaluated in closed form from their
//! start instant so motion is frame-rate independent and deterministic in tests.
use crate::{
    event::{ScrollEvent, ScrollSource, ScrollUnit},
    ui::Axis,
};
use std::{
    collections::VecDeque,
    f64::consts::PI,
    time::{Duration, Instant},
};
use thornyui::{
    Bounds, Quad, Rgba, Scene, Theme,
    anim::{Animated, Transition},
    theme::TEXT_CONTROL,
};

/// Deceleration rate per millisecond during kinetic coasting.
const DECEL_RATE: f64 = 0.996;
/// Natural frequency (rad/s) for critically damped overscroll spring-back.
const SPRING_OMEGA: f64 = 2.0 * PI / 0.32;
/// Duration (seconds) of the ease-out that carries the view to each new mouse wheel target.
const WHEEL_DURATION_S: f64 = 0.21;
/// Rubber-band resistance: visual pixels moved per pixel pulled just past an edge.
const RUBBER_COEFF: f32 = 0.9;
/// Share of the viewport that limits how far content can be pulled past an edge.
const RUBBER_LIMIT_FRACTION: f32 = 0.2;
/// Smallest and largest overscroll limit (logical px), whatever the viewport size.
const RUBBER_LIMIT_RANGE: (f32, f32) = (20.0, 120.0);
/// Share of the overscroll limit a fling that hits an edge may bounce past it.
const EDGE_BOUNCE_FRACTION: f64 = 0.15;
/// Minimum velocity (logical px/s) to launch kinetic coasting on finger lift.
const MIN_FLING_VELOCITY: f32 = 50.0;
/// Maximum clamped fling velocity (logical px/s).
const MAX_FLING_VELOCITY: f32 = 8000.0;
/// Velocity (logical px/s) below which a coast comes to rest.
const STOP_VELOCITY: f32 = 5.0;
/// Maximum velocity sample age for the velocity tracker (seconds).
const VELOCITY_WINDOW_S: f64 = 0.10;
/// Pause gap (seconds) that resets velocity history before lift-off.
const VELOCITY_PAUSE_GAP_S: f64 = 0.045;
/// Maximum samples kept in the velocity tracker.
const MAX_VELOCITY_SAMPLES: usize = 20;
/// Lines scrolled per standard mouse wheel detent.
const LINES_PER_NOTCH: f32 = 4.0;
/// How long an auto-hiding scrollbar stays visible after scrolling ends.
const SCROLLBAR_HOLD: Duration = Duration::from_millis(800);
/// How long an auto-hiding scrollbar takes to fade out.
const SCROLLBAR_FADE: Duration = Duration::from_millis(300);

/// Initial travel (logical px) used to lock a 2D finger, touch or stylus gesture onto one axis.
const AXIS_LOCK_DECIDE_PX: f32 = 6.0;
/// Minor/major ratio at gesture start that opts directly into free 2D panning (~33°–57°).
const AXIS_LOCK_DIAGONAL_RATIO: f32 = 0.65;
/// Cross/primary ratio absorbed as natural hand angle while locked (~26.5° cone).
const AXIS_LOCK_CONE_RATIO: f32 = 0.50;
/// Net deliberate cross-axis travel (logical px) beyond the cone needed to unlock 2D panning.
const AXIS_LOCK_BREAK_PX: f32 = 48.0;
/// Idle gap between trackpad events that starts a fresh axis-lock decision.
const AXIS_LOCK_IDLE_RESET: Duration = Duration::from_millis(180);

/// Hit-target thickness of an overlay scrollbar track, in logical pixels.
pub const SCROLLBAR_HIT_WIDTH: f32 = 12.0;
/// Resting visual thickness of an overlay scrollbar thumb, in logical pixels.
const SCROLLBAR_THIN: f32 = 4.0;
/// Expanded visual thickness of a hovered or dragged scrollbar thumb, in logical pixels.
const SCROLLBAR_WIDE: f32 = 7.0;
/// Margin between the scrollbar and the viewport edge.
const SCROLLBAR_MARGIN: f32 = 2.0;
/// Gap between the edges of the painted track and the thumb inside it, in logical pixels.
const SCROLLBAR_TRACK_PAD: f32 = 1.5;
// The painted track has to fit inside the hit area, which the margin is part of.
const _: () =
    assert!(SCROLLBAR_MARGIN + SCROLLBAR_WIDE + 2.0 * SCROLLBAR_TRACK_PAD <= SCROLLBAR_HIT_WIDTH);
/// Minimum scrollbar thumb length along the scrolling axis.
const SCROLLBAR_MIN_THUMB: f32 = 28.0;

fn decel_tau() -> f64 {
    -1.0 / (1000.0 * DECEL_RATE.ln())
}

/// Which axes a scrollable container may scroll along.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollAxes {
    /// Scroll vertically only.
    #[default]
    Vertical,
    /// Scroll horizontally only.
    Horizontal,
    /// Scroll along both axes.
    Both,
}

impl ScrollAxes {
    /// Whether horizontal scrolling is allowed.
    pub const fn horizontal(self) -> bool {
        matches!(self, Self::Horizontal | Self::Both)
    }

    /// Whether vertical scrolling is allowed.
    pub const fn vertical(self) -> bool {
        matches!(self, Self::Vertical | Self::Both)
    }
}

/// When overlay scrollbars are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollbarVisibility {
    /// Overlay scrollbars fade in while scrolling or hovering and fade out when idle.
    #[default]
    Auto,
    /// Scrollbars stay visible whenever the axis overflows.
    Always,
    /// Scrollbars are never drawn.
    Never,
}

/// Whether scrolling activates only when content overflows or is always enabled (with bounce).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollPolicy {
    /// Scrolling is disabled while content fits within bounds and turns on only on overflow.
    #[default]
    OverflowOnly,
    /// Scrolling and trackpad, touch and stylus overscroll bounce are active even when content
    /// fits, as on list views and carousels.
    Always,
}

/// Least-squares velocity estimator over a sliding window of gesture samples.
#[derive(Clone, Debug, Default)]
pub struct VelocityTracker {
    samples: VecDeque<(f64, f64)>,
    cumulative: f64,
    origin: Option<Instant>,
}

impl VelocityTracker {
    /// Clears all recorded samples.
    pub fn reset(&mut self) {
        self.samples.clear();
        self.cumulative = 0.0;
        self.origin = None;
    }

    /// Records an incremental displacement `delta` at `now`.
    pub fn add_delta(&mut self, delta: f32, now: Instant) {
        let origin = *self.origin.get_or_insert(now);
        let t = now.saturating_duration_since(origin).as_secs_f64();
        if let Some(&(last_t, _)) = self.samples.back()
            && t - last_t > VELOCITY_PAUSE_GAP_S
        {
            self.samples.clear();
            self.cumulative = 0.0;
            self.origin = Some(now);
            self.samples.push_back((0.0, 0.0));
            self.cumulative = f64::from(delta);
            self.samples.push_back((0.001, self.cumulative));
            return;
        }
        if self.samples.is_empty() {
            self.samples.push_back((t, 0.0));
        }
        self.cumulative += f64::from(delta);
        // If two events share the exact same Instant, nudge slightly or replace the last point
        // while keeping the cumulative displacement intact.
        if let Some(last) = self.samples.back_mut()
            && (t - last.0).abs() < 1e-6
        {
            last.1 = self.cumulative;
        } else {
            self.samples.push_back((t, self.cumulative));
        }
        while self.samples.len() > MAX_VELOCITY_SAMPLES {
            self.samples.pop_front();
        }
        let cutoff = t - VELOCITY_WINDOW_S;
        while self.samples.len() > 2 && self.samples.front().is_some_and(|&(st, _)| st < cutoff) {
            self.samples.pop_front();
        }
    }

    /// Estimates velocity in logical pixels per second at `now`, clamped to `±MAX_FLING_VELOCITY`.
    pub fn velocity(&self, now: Instant) -> f32 {
        let Some(origin) = self.origin else {
            return 0.0;
        };
        let now_t = now.saturating_duration_since(origin).as_secs_f64();
        let Some(&(last_t, _)) = self.samples.back() else {
            return 0.0;
        };
        if now_t - last_t > VELOCITY_PAUSE_GAP_S || self.samples.len() < 2 {
            return 0.0;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "sample count is at most MAX_VELOCITY_SAMPLES (20)"
        )]
        let n = self.samples.len() as f64;
        let mean_t = self.samples.iter().map(|&(t, _)| t).sum::<f64>() / n;
        let mean_x = self.samples.iter().map(|&(_, x)| x).sum::<f64>() / n;
        let mut num = 0.0;
        let mut den = 0.0;
        for &(t, x) in &self.samples {
            let dt = t - mean_t;
            num += dt * (x - mean_x);
            den += dt * dt;
        }
        if den < 1e-8 {
            return 0.0;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "velocity is clamped to ±8000 px/s"
        )]
        let velocity = (num / den) as f32;
        if velocity.abs() < MIN_FLING_VELOCITY {
            0.0
        } else {
            velocity.clamp(-MAX_FLING_VELOCITY, MAX_FLING_VELOCITY)
        }
    }
}

/// The distance (logical px) that overscroll approaches but never reaches in a `viewport`.
fn rubber_limit(viewport: f32) -> f32 {
    (viewport * RUBBER_LIMIT_FRACTION).clamp(RUBBER_LIMIT_RANGE.0, RUBBER_LIMIT_RANGE.1)
}

/// Rubber-band overscroll mapping: resists smoothly as `raw` grows past 0 and approaches a
/// share of `viewport` (`RUBBER_LIMIT_FRACTION`, clamped to `RUBBER_LIMIT_RANGE`).
pub fn rubber_band(raw: f32, viewport: f32) -> f32 {
    if raw == 0.0 {
        return 0.0;
    }
    let dim = rubber_limit(viewport);
    raw.signum() * (1.0 - 1.0 / (raw.abs() * RUBBER_COEFF / dim + 1.0)) * dim
}

/// Inverse of [`rubber_band`], used so grabbing mid-bounce preserves continuity without jumping.
pub fn inv_rubber_band(visual: f32, viewport: f32) -> f32 {
    if visual == 0.0 {
        return 0.0;
    }
    let dim = rubber_limit(viewport);
    let abs = visual.abs().min(dim * 0.95);
    visual.signum() * (abs * dim) / (RUBBER_COEFF * (dim - abs))
}

#[derive(Clone, Copy, Debug, Default)]
enum AxisMode {
    #[default]
    Idle,
    /// Direct 1:1 tracking (trackpad fingers down, or a touch or stylus drag active).
    Dragging { raw_overscroll: f32 },
    /// Inertial kinetic coasting after fingers lift.
    Coasting {
        start_at: Instant,
        start_offset: f32,
        start_velocity: f32,
    },
    /// Critically-damped spring returning from overscroll or snapping to a target.
    Spring {
        start_at: Instant,
        target: f32,
        x0: f32,
        v0: f32,
    },
    /// A move the application asked for, following [`AxisPhysics::script`].
    Scripted,
    /// Cubic ease-out from `from` to a mouse wheel `target` over [`WHEEL_DURATION_S`]. Both ends
    /// lie in `[0, max_scroll]`, so it never overscrolls.
    WheelSmooth {
        start_at: Instant,
        from: f32,
        target: f32,
    },
}

/// Physics state for one scrolling axis (horizontal or vertical).
#[derive(Clone, Debug, Default)]
pub struct AxisPhysics {
    /// Visual scroll offset in logical pixels (`< 0` or `> max_scroll` during overscroll).
    pub offset: f32,
    /// Current instantaneous velocity in logical pixels per second.
    pub velocity: f32,
    /// Maximum clamped scroll offset `(content - viewport).max(0.0)`.
    pub max_scroll: f32,
    /// Viewport extent along this axis.
    pub viewport: f32,
    mode: AxisMode,
    tracker: VelocityTracker,
    /// The offset of a move the application asked for, while the mode is
    /// [`AxisMode::Scripted`].
    script: Animated<f32>,
}

impl AxisPhysics {
    /// Updates the axis bounds after layout. Clamps idle/wheel offsets if content shrank.
    pub fn set_bounds(&mut self, content: f32, viewport: f32) {
        self.viewport = viewport.max(0.0);
        self.max_scroll = (content - self.viewport).max(0.0);
        match &mut self.mode {
            AxisMode::Idle => {
                self.offset = self.offset.clamp(0.0, self.max_scroll);
                self.velocity = 0.0;
            }
            AxisMode::WheelSmooth { from, target, .. } => {
                *from = from.clamp(0.0, self.max_scroll);
                *target = target.clamp(0.0, self.max_scroll);
                self.offset = self.offset.clamp(0.0, self.max_scroll);
            }
            AxisMode::Scripted => {
                let target = self.script.target();
                if target > self.max_scroll {
                    self.script.jump_target(self.max_scroll);
                }
                self.offset = self.offset.clamp(0.0, self.max_scroll);
            }
            AxisMode::Dragging { .. } | AxisMode::Coasting { .. } | AxisMode::Spring { .. } => {}
        }
    }

    /// Whether this axis currently has room to scroll (`max_scroll > 0`).
    pub fn overflows(&self) -> bool {
        self.max_scroll > 0.5
    }

    /// Whether the axis is currently overscrolled past either edge.
    pub fn is_overscrolled(&self) -> bool {
        self.offset < -0.01 || self.offset > self.max_scroll + 0.01
    }

    /// Whether this axis is currently animating (coasting, springing or smoothing a wheel step).
    pub const fn is_animating(&self) -> bool {
        matches!(
            self.mode,
            AxisMode::Coasting { .. }
                | AxisMode::Spring { .. }
                | AxisMode::WheelSmooth { .. }
                | AxisMode::Scripted
        )
    }

    /// Whether this axis is actively coasting fast enough that a touch or stylus down should stop
    /// it.
    pub fn is_flinging(&self) -> bool {
        matches!(self.mode, AxisMode::Coasting { .. }) && self.velocity.abs() > MIN_FLING_VELOCITY
    }

    /// Begins a direct-manipulation drag (trackpad, touchscreen or stylus), immediately catching any
    /// ongoing fling or spring without jumping.
    pub fn begin_drag(&mut self) {
        let raw_overscroll = if self.offset < 0.0 {
            inv_rubber_band(self.offset, self.viewport)
        } else if self.offset > self.max_scroll {
            inv_rubber_band(self.offset - self.max_scroll, self.viewport)
        } else {
            0.0
        };
        self.mode = AxisMode::Dragging { raw_overscroll };
        self.velocity = 0.0;
        self.tracker.reset();
    }

    /// Applies a direct-manipulation pixel `delta` (positive moves the viewport forward through
    /// content). When `allow_overscroll` is true, pulling past `[0, max_scroll]` rubber-bands.
    pub fn drag_delta(&mut self, delta: f32, allow_overscroll: bool, now: Instant) {
        if !matches!(self.mode, AxisMode::Dragging { .. }) {
            self.begin_drag();
        }
        self.tracker.add_delta(delta, now);
        let AxisMode::Dragging { raw_overscroll } = &mut self.mode else {
            return;
        };
        if !allow_overscroll {
            *raw_overscroll = 0.0;
            self.offset = (self.offset + delta).clamp(0.0, self.max_scroll);
            return;
        }
        if *raw_overscroll < 0.0 {
            let next = *raw_overscroll + delta;
            if next <= 0.0 {
                *raw_overscroll = next;
                self.offset = rubber_band(next, self.viewport);
            } else {
                *raw_overscroll = 0.0;
                self.offset = 0.0;
                self.apply_in_bounds_or_overscroll(next);
            }
        } else if *raw_overscroll > 0.0 {
            let next = *raw_overscroll + delta;
            if next >= 0.0 {
                *raw_overscroll = next;
                self.offset = self.max_scroll + rubber_band(next, self.viewport);
            } else {
                *raw_overscroll = 0.0;
                self.offset = self.max_scroll;
                self.apply_in_bounds_or_overscroll(next);
            }
        } else {
            self.apply_in_bounds_or_overscroll(delta);
        }
    }

    fn apply_in_bounds_or_overscroll(&mut self, delta: f32) {
        let next = self.offset + delta;
        let AxisMode::Dragging { raw_overscroll } = &mut self.mode else {
            return;
        };
        if next < 0.0 {
            *raw_overscroll = next;
            self.offset = rubber_band(next, self.viewport);
        } else if next > self.max_scroll {
            let over = next - self.max_scroll;
            *raw_overscroll = over;
            self.offset = self.max_scroll + rubber_band(over, self.viewport);
        } else {
            *raw_overscroll = 0.0;
            self.offset = next;
        }
    }

    /// Ends a direct-manipulation drag and launches either spring-back (if overscrolled),
    /// snap-to-target spring (if `snap` returns `Some(target)`), or kinetic coasting.
    pub fn end_drag(
        &mut self,
        now: Instant,
        reduce_motion: bool,
        snap: Option<&dyn Fn(f32) -> f32>,
    ) {
        let velocity = self.tracker.velocity(now);
        self.tracker.reset();
        if reduce_motion {
            let target = snap.map_or_else(
                || self.offset.clamp(0.0, self.max_scroll),
                |s| s(self.offset).clamp(0.0, self.max_scroll),
            );
            self.offset = target;
            self.velocity = 0.0;
            self.mode = AxisMode::Idle;
            return;
        }
        if self.is_overscrolled() {
            let edge = self.offset.clamp(0.0, self.max_scroll);
            let velocity = self.release_velocity_past_edge(velocity, self.offset - edge);
            self.start_spring(edge, velocity, now);
            return;
        }
        if let Some(snap_fn) = snap {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "projected offset is a small logical pixel coordinate"
            )]
            let projected = (f64::from(self.offset) + f64::from(velocity) * decel_tau()) as f32;
            let target = snap_fn(projected).clamp(0.0, self.max_scroll);
            if (target - self.offset).abs() > 0.25 || velocity.abs() > MIN_FLING_VELOCITY {
                self.start_spring(target, velocity, now);
            } else {
                self.offset = target;
                self.velocity = 0.0;
                self.mode = AxisMode::Idle;
            }
            return;
        }
        if velocity.abs() >= MIN_FLING_VELOCITY {
            self.velocity = velocity;
            self.mode = AxisMode::Coasting {
                start_at: now,
                start_offset: self.offset,
                start_velocity: velocity,
            };
        } else {
            self.velocity = 0.0;
            self.mode = AxisMode::Idle;
        }
    }

    /// The velocity the spring-back starts with when a drag that measured `hand_velocity` lets go
    /// `overscroll` visual pixels past an edge.
    ///
    /// The hand moves the content by the slope of [`rubber_band`], so the content's own velocity
    /// at release is the hand velocity scaled by that slope. Handing the spring that velocity keeps
    /// the motion continuous. A flick away from the content is also capped so the spring peaks
    /// before the rubber-band limit: the peak of a critically damped spring that starts at `x0`
    /// with `v0` in the same direction is at most `x0 + v0 / (omega * e)`.
    fn release_velocity_past_edge(&self, hand_velocity: f32, overscroll: f32) -> f32 {
        let limit = rubber_limit(self.viewport);
        let depth = overscroll.abs().min(limit);
        let slope = RUBBER_COEFF * (1.0 - depth / limit).powi(2);
        let velocity = hand_velocity * slope;
        if velocity * overscroll <= 0.0 {
            return velocity;
        }
        #[expect(clippy::cast_possible_truncation, reason = "spring constant")]
        let max_outward = (limit - depth) * (SPRING_OMEGA * std::f64::consts::E) as f32;
        velocity.clamp(-max_outward, max_outward)
    }

    /// Launches a critically-damped spring from the current offset to `target`.
    pub fn start_spring(&mut self, target: f32, velocity: f32, now: Instant) {
        self.velocity = velocity;
        self.mode = AxisMode::Spring {
            start_at: now,
            target,
            x0: self.offset - target,
            v0: velocity,
        };
    }

    /// Applies a mouse wheel scroll delta (in pixels): eases from the current offset to the
    /// clamped target over 110 ms without overscrolling. Steps that arrive during the
    /// ease add to its target and restart it from where the view is at `now`.
    pub fn wheel_delta(&mut self, delta_px: f32, now: Instant, reduce_motion: bool) {
        let base = match self.mode {
            AxisMode::WheelSmooth {
                start_at,
                from,
                target,
            } => {
                (self.offset, self.velocity) = wheel_ease(now, start_at, from, target);
                target
            }
            _ => self.offset.clamp(0.0, self.max_scroll),
        };
        let target = (base + delta_px).clamp(0.0, self.max_scroll);
        if reduce_motion {
            self.offset = target;
            self.velocity = 0.0;
            self.mode = AxisMode::Idle;
            return;
        }
        self.offset = self.offset.clamp(0.0, self.max_scroll);
        self.mode = AxisMode::WheelSmooth {
            start_at: now,
            from: self.offset,
            target,
        };
    }

    /// Moves to `target`, clamped to the scroll range, with `transition`: from where the view is
    /// and, on a spring, with the velocity it has, so a scroll the application asks for while a
    /// fling coasts carries the fling's momentum. Any input from the user takes over.
    pub fn animate_to(
        &mut self,
        target: f32,
        transition: &Transition,
        now: Instant,
        reduce_motion: bool,
    ) {
        let target = target.clamp(0.0, self.max_scroll);
        if reduce_motion || transition.is_instant() {
            self.set_offset_clamped(target);
            return;
        }
        if !matches!(self.mode, AxisMode::Scripted) {
            self.script = Animated::new(self.offset);
            if let Transition::Spring { spring, delay } = transition
                && delay.is_zero()
            {
                self.script.spring_to(target, *spring, self.velocity, now);
                self.mode = AxisMode::Scripted;
                self.tracker.reset();
                return;
            }
        }
        self.script.animate_to(target, transition, now);
        self.mode = AxisMode::Scripted;
        self.tracker.reset();
    }

    /// Where the view is heading: the end of a move the application asked for, or the offset.
    pub fn target(&self) -> f32 {
        match self.mode {
            AxisMode::Scripted => self.script.target(),
            _ => self.offset,
        }
    }

    /// Applies a direct pixel offset (e.g. continuous trackpoint or scrollbar drag), clamped.
    pub fn set_offset_clamped(&mut self, offset: f32) {
        self.offset = offset.clamp(0.0, self.max_scroll);
        self.velocity = 0.0;
        self.mode = AxisMode::Idle;
        self.tracker.reset();
    }

    /// Advances the active animation to `now`. Returns `true` if still animating.
    pub fn tick(&mut self, now: Instant, scale: f32, allow_overscroll: bool) -> bool {
        let eps = 0.25 / scale.max(1.0);
        match self.mode {
            AxisMode::Idle | AxisMode::Dragging { .. } => false,
            AxisMode::Scripted => {
                self.offset = self.script.value(now);
                self.velocity = self.script.velocity(now);
                if self.script.settle(now) {
                    true
                } else {
                    self.offset = self.script.target();
                    self.velocity = 0.0;
                    self.mode = AxisMode::Idle;
                    false
                }
            }
            AxisMode::WheelSmooth {
                start_at,
                from,
                target,
            } => {
                let elapsed = now.saturating_duration_since(start_at).as_secs_f64();
                if elapsed >= WHEEL_DURATION_S {
                    self.offset = target;
                    self.velocity = 0.0;
                    self.mode = AxisMode::Idle;
                    false
                } else {
                    let (offset, velocity) = wheel_ease(now, start_at, from, target);
                    self.offset = offset.clamp(0.0, self.max_scroll);
                    self.velocity = velocity;
                    true
                }
            }
            AxisMode::Coasting {
                start_at,
                start_offset,
                start_velocity,
            } => self.tick_coasting(
                now,
                start_at,
                start_offset,
                start_velocity,
                eps,
                allow_overscroll,
            ),
            AxisMode::Spring {
                start_at,
                target,
                x0,
                v0,
            } => self.tick_spring(now, start_at, target, x0, v0, eps),
        }
    }

    fn tick_coasting(
        &mut self,
        now: Instant,
        start_at: Instant,
        start_offset: f32,
        start_velocity: f32,
        eps: f32,
        allow_overscroll: bool,
    ) -> bool {
        let tau = decel_tau();
        let t = now.saturating_duration_since(start_at).as_secs_f64();
        let v0 = f64::from(start_velocity);
        let x0 = f64::from(start_offset);
        let decay = (-t / tau).exp();
        let x = x0 + v0 * tau * (1.0 - decay);
        let v = v0 * decay;
        let max = f64::from(self.max_scroll);

        // Check if coast crossed either boundary.
        let hit_edge = if x < 0.0 && v0 < 0.0 {
            Some(0.0_f64)
        } else if x > max && v0 > 0.0 {
            Some(max)
        } else {
            None
        };

        if let Some(edge) = hit_edge {
            if !allow_overscroll {
                #[expect(clippy::cast_possible_truncation, reason = "scroll edge")]
                let edge_f32 = edge as f32;
                self.offset = edge_f32;
                self.velocity = 0.0;
                self.mode = AxisMode::Idle;
                return false;
            }
            // Solve analytically for the exact instant the fling hits `edge`:
            // x0 + v0 * tau * (1 - exp(-t_e / tau)) = edge
            let ratio = (edge - x0) / (v0 * tau);
            let t_edge = if ratio > 0.0 && ratio < 1.0 {
                -tau * (1.0 - ratio).ln()
            } else {
                0.0
            };
            let v_edge = v0 * (-t_edge / tau).exp();
            // Cap edge impact velocity so the peak overshoot v_e / (omega * e) stays within
            // EDGE_BOUNCE_FRACTION of the rubber-band limit.
            let max_peak = f64::from(rubber_limit(self.viewport)) * EDGE_BOUNCE_FRACTION;
            let max_v_edge = max_peak * SPRING_OMEGA * std::f64::consts::E;
            #[expect(clippy::cast_possible_truncation, reason = "bounded velocity")]
            let capped_v = v_edge.clamp(-max_v_edge, max_v_edge) as f32;
            #[expect(clippy::cast_possible_truncation, reason = "scroll edge")]
            let edge_f32 = edge as f32;
            let edge_instant = start_at + Duration::from_secs_f64(t_edge.max(0.0));
            self.offset = edge_f32;
            self.mode = AxisMode::Spring {
                start_at: edge_instant,
                target: edge_f32,
                x0: 0.0,
                v0: capped_v,
            };
            return self.tick_spring(now, edge_instant, edge_f32, 0.0, capped_v, eps);
        }

        #[expect(clippy::cast_possible_truncation, reason = "scroll coordinates")]
        let (x_f32, v_f32) = (x as f32, v as f32);
        self.offset = x_f32;
        self.velocity = v_f32;
        let remaining = (v * tau).abs();
        if v.abs() < f64::from(STOP_VELOCITY) || remaining < f64::from(eps) {
            self.offset = self.offset.clamp(0.0, self.max_scroll);
            self.velocity = 0.0;
            self.mode = AxisMode::Idle;
            false
        } else {
            true
        }
    }

    fn tick_spring(
        &mut self,
        now: Instant,
        start_at: Instant,
        target: f32,
        x0: f32,
        v0: f32,
        eps: f32,
    ) -> bool {
        let t = now.saturating_duration_since(start_at).as_secs_f64();
        let x0 = f64::from(x0);
        let v0 = f64::from(v0);
        let omega = SPRING_OMEGA;
        let exp = (-omega * t).exp();
        let c2 = v0 + omega * x0;
        let disp = (x0 + c2 * t) * exp;
        let vel = (v0 - omega * c2 * t) * exp;

        #[expect(clippy::cast_possible_truncation, reason = "scroll coordinates")]
        let (offset, velocity) = ((f64::from(target) + disp) as f32, vel as f32);
        self.offset = offset;
        self.velocity = velocity;

        if t > 0.01 && disp.abs() < f64::from(eps) && vel.abs() < 2.0 {
            self.offset = target;
            self.velocity = 0.0;
            self.mode = AxisMode::Idle;
            false
        } else {
            true
        }
    }
}

/// Offset and velocity (logical px/s) `now` on the cubic ease-out from `from` to `target` that
/// started at `start_at` and lasts [`WHEEL_DURATION_S`].
fn wheel_ease(now: Instant, start_at: Instant, from: f32, target: f32) -> (f32, f32) {
    let elapsed = now.saturating_duration_since(start_at).as_secs_f64();
    let remaining = 1.0 - (elapsed / WHEEL_DURATION_S).min(1.0);
    let distance = f64::from(target - from);
    let offset = f64::from(from) + distance * (1.0 - remaining.powi(3));
    let velocity = 3.0 * distance * remaining.powi(2) / WHEEL_DURATION_S;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "offset lies between two scroll offsets and velocity is a few thousand px/s"
    )]
    (offset as f32, velocity as f32)
}

/// How far content must scroll along one axis, forward being positive, so that the span
/// `(start, len)` shows inside the view `(view_start, view_len)`. A span longer than the view
/// lines up with its start.
fn reveal_shift((view_start, view_len): (f32, f32), (start, len): (f32, f32)) -> f32 {
    let hidden_before = start - view_start;
    let hidden_after = start + len - (view_start + view_len);
    if hidden_before < 0.0 {
        hidden_before
    } else if hidden_after > 0.0 {
        hidden_after.min(hidden_before)
    } else {
        0.0
    }
}

#[derive(Clone, Copy, Debug)]
enum AxisLock {
    Undecided { acc_x: f32, acc_y: f32 },
    LockedVertical { cross_drift: f32 },
    LockedHorizontal { cross_drift: f32 },
    Free,
}

impl Default for AxisLock {
    fn default() -> Self {
        Self::Undecided {
            acc_x: 0.0,
            acc_y: 0.0,
        }
    }
}

fn advance_cross_drift(mut drift: f32, d_cross: f32, d_primary: f32) -> f32 {
    drift += d_cross;
    let bleed = d_primary.abs() * AXIS_LOCK_CONE_RATIO;
    if drift.abs() <= bleed {
        0.0
    } else {
        drift - drift.signum() * bleed
    }
}

/// Where a scroll request puts an element inside the viewport, as CSS `scrollIntoView`'s
/// `block` and `inline` options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollAlign {
    /// Moves as little as shows the element, and not at all when it already shows.
    #[default]
    Nearest,
    /// Lines the element's start up with the viewport's.
    Start,
    /// Centers the element.
    Center,
    /// Lines the element's end up with the viewport's.
    End,
}

/// What a scroll container scrolls to when the application asks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollTarget {
    /// These offsets from the start of the content, along the axes given.
    Offset {
        /// The horizontal offset, or `None` to leave it.
        x: Option<f32>,
        /// The vertical offset, or `None` to leave it.
        y: Option<f32>,
    },
    /// Wherever shows `bounds`, in window coordinates as last laid out, as `align` asks.
    Show {
        /// The rectangle to show.
        bounds: Bounds,
        /// Where it lands.
        align: ScrollAlign,
    },
}

/// A scroll the application asked for: where to, and how to get there.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollRequest {
    /// Where to scroll.
    pub target: ScrollTarget,
    /// How the view moves there.
    pub transition: Transition,
}

/// Retained state for a 2D scrollable container, including scrollbar fade and drag state.
#[derive(Clone, Debug, Default)]
pub struct ScrollState {
    /// Horizontal physics.
    pub x: AxisPhysics,
    /// Vertical physics.
    pub y: AxisPhysics,
    /// Current overlay scrollbar opacity from 0 to 1.
    pub bar_opacity: f32,
    /// When the scrollbar last showed motion or was held, which the pause before it fades
    /// counts from.
    bar_active_at: Option<Instant>,
    /// Whether the last [`ScrollState::tick`] found the scrollbar held showing by hover, a thumb
    /// drag or a finger on the content. The pause before fading starts at the first tick after
    /// it is let go.
    bar_held: bool,
    /// Which scrollbar is hovered.
    pub bar_hovered: Option<Axis>,
    /// Active scrollbar thumb drag: `(axis, grab_offset_in_thumb)`.
    pub bar_drag: Option<(Axis, f32)>,
    /// Directional axis lock for 2D trackpad, touch and stylus gestures.
    axis_lock: AxisLock,
    /// Timestamp of the last 2D finger, touch or stylus sample, for resetting the axis lock after
    /// a pause.
    last_gesture_at: Option<Instant>,
}

impl ScrollState {
    /// Updates content and viewport dimensions for both axes.
    pub fn set_bounds(&mut self, content_w: f32, content_h: f32, view_w: f32, view_h: f32) {
        self.x.set_bounds(content_w, view_w);
        self.y.set_bounds(content_h, view_h);
    }

    /// Visual scroll offset snapped to physical pixels so text does not shimmer during motion.
    pub fn snapped_offset(&self, scale: f32) -> (f32, f32) {
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        (
            (self.x.offset * s).round() / s,
            (self.y.offset * s).round() / s,
        )
    }

    /// Jumps without animation just far enough that as much of `target` as fits lies inside
    /// `viewport`, along the `axes` that overflow. Both rectangles are in window coordinates as
    /// last laid out, which used the offset snapped at `scale`. Returns whether the offset moved.
    pub fn reveal(
        &mut self,
        viewport: Bounds,
        target: Bounds,
        axes: ScrollAxes,
        scale: f32,
    ) -> bool {
        let (laid_x, laid_y) = self.snapped_offset(scale);
        let mut moved = false;
        for (allowed, phys, laid, view, span) in [
            (
                axes.horizontal(),
                &mut self.x,
                laid_x,
                (viewport.x, viewport.width),
                (target.x, target.width),
            ),
            (
                axes.vertical(),
                &mut self.y,
                laid_y,
                (viewport.y, viewport.height),
                (target.y, target.height),
            ),
        ] {
            if !allowed || !phys.overflows() {
                continue;
            }
            let shift = reveal_shift(view, span);
            if shift.abs() < 0.01 {
                continue;
            }
            let before = phys.offset;
            phys.set_offset_clamped(laid + shift);
            moved |= (phys.offset - before).abs() >= 0.01;
        }
        moved
    }

    /// Moves to the offsets given, along the axes given, with `transition`; see
    /// [`AxisPhysics::animate_to`]. Returns whether anything moves.
    pub fn scroll_to(
        &mut self,
        (x, y): (Option<f32>, Option<f32>),
        transition: &Transition,
        now: Instant,
        reduce_motion: bool,
    ) -> bool {
        let mut moved = false;
        for (phys, target) in [(&mut self.x, x), (&mut self.y, y)] {
            let Some(target) = target else {
                continue;
            };
            let before = phys.target();
            phys.animate_to(target, transition, now, reduce_motion);
            moved |= (phys.target() - before).abs() >= 0.01 || phys.is_animating();
        }
        if moved {
            self.poke_scrollbar(now);
        }
        moved
    }

    /// The offsets that show `target`, a rectangle in window coordinates as last laid out,
    /// inside `viewport` as `align` asks, along the `axes` that overflow; `None` for an axis
    /// that need not move. The layout used the offset snapped at `scale`.
    pub fn offsets_showing(
        &self,
        viewport: Bounds,
        target: Bounds,
        align: ScrollAlign,
        axes: ScrollAxes,
        scale: f32,
    ) -> (Option<f32>, Option<f32>) {
        let (laid_x, laid_y) = self.snapped_offset(scale);
        let offset_along =
            |allowed: bool, phys: &AxisPhysics, laid: f32, view: (f32, f32), span: (f32, f32)| {
                if !allowed || !phys.overflows() {
                    return None;
                }
                let shift = match align {
                    ScrollAlign::Nearest => reveal_shift(view, span),
                    ScrollAlign::Start => span.0 - view.0,
                    ScrollAlign::Center => (span.0 + span.1 / 2.0) - (view.0 + view.1 / 2.0),
                    ScrollAlign::End => (span.0 + span.1) - (view.0 + view.1),
                };
                (shift.abs() >= 0.01).then(|| (laid + shift).clamp(0.0, phys.max_scroll))
            };
        (
            offset_along(
                axes.horizontal(),
                &self.x,
                laid_x,
                (viewport.x, viewport.width),
                (target.x, target.width),
            ),
            offset_along(
                axes.vertical(),
                &self.y,
                laid_y,
                (viewport.y, viewport.height),
                (target.y, target.height),
            ),
        )
    }

    /// Where the view is heading along both axes; see [`AxisPhysics::target`].
    pub fn target(&self) -> (f32, f32) {
        (self.x.target(), self.y.target())
    }

    /// Whether either axis is actively flinging.
    pub fn is_flinging(&self) -> bool {
        self.x.is_flinging() || self.y.is_flinging()
    }

    /// Marks the overlay scrollbar as active (visible) at `now`.
    pub fn poke_scrollbar(&mut self, now: Instant) {
        self.bar_opacity = 1.0;
        self.bar_active_at = Some(now);
    }

    /// Whether the container needs an animation frame: scroll physics are running, or the
    /// scrollbar shows without anything holding it and has yet to pause and fade.
    pub fn is_animating(&self, visibility: ScrollbarVisibility) -> bool {
        let bar_fading = visibility == ScrollbarVisibility::Auto
            && self.bar_opacity > 0.0
            && self.bar_hovered.is_none()
            && self.bar_drag.is_none();
        self.x.is_animating() || self.y.is_animating() || bar_fading
    }

    /// Handles a pointer [`ScrollEvent`]. Returns `true` if the container consumed it.
    #[expect(
        clippy::too_many_arguments,
        reason = "scroll handling takes axes, policy, line height, snap hook and timing"
    )]
    pub fn handle_scroll(
        &mut self,
        event: &ScrollEvent,
        axes: ScrollAxes,
        policy: ScrollPolicy,
        line_height: f32,
        now: Instant,
        reduce_motion: bool,
        snap_x: Option<&dyn Fn(f32) -> f32>,
        snap_y: Option<&dyn Fn(f32) -> f32>,
    ) -> bool {
        let can_x = axes.horizontal() && (policy == ScrollPolicy::Always || self.x.overflows());
        let can_y = axes.vertical() && (policy == ScrollPolicy::Always || self.y.overflows());
        if !can_x && !can_y {
            return false;
        }

        // For horizontal-only scrollers (like carousels), map vertical wheel motion to horizontal.
        let (mut dx, mut dy) = (event.delta_x, event.delta_y);
        let (mut stop_x, mut stop_y) = (event.stop_x, event.stop_y);
        if can_x && !can_y && dx == 0.0 && dy != 0.0 {
            dx = dy;
            dy = 0.0;
        }
        if can_x && !can_y && !stop_x && stop_y {
            stop_x = true;
            stop_y = false;
        }

        let handled = match event.source {
            ScrollSource::Wheel => self.handle_wheel(
                dx,
                dy,
                event.unit,
                can_x,
                can_y,
                line_height,
                now,
                reduce_motion,
                snap_x,
                snap_y,
            ),
            ScrollSource::Finger => self.handle_finger(
                (dx, dy),
                (stop_x, stop_y),
                event.unit,
                (can_x, can_y),
                line_height,
                now,
                reduce_motion,
                snap_x,
                snap_y,
            ),
            ScrollSource::Continuous => {
                self.handle_continuous(dx, dy, event.unit, can_x, can_y, line_height)
            }
        };
        if handled {
            self.poke_scrollbar(now);
        }
        handled
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper for mouse wheel scroll"
    )]
    fn handle_wheel(
        &mut self,
        dx: f32,
        dy: f32,
        unit: ScrollUnit,
        can_x: bool,
        can_y: bool,
        line_height: f32,
        now: Instant,
        reduce_motion: bool,
        snap_x: Option<&dyn Fn(f32) -> f32>,
        snap_y: Option<&dyn Fn(f32) -> f32>,
    ) -> bool {
        let to_px = |delta: f32, viewport: f32| match unit {
            ScrollUnit::Lines => {
                let step = (line_height * LINES_PER_NOTCH).min((viewport * 0.8).max(24.0));
                delta * step
            }
            ScrollUnit::Pixels => delta,
        };
        let mut handled = false;
        for (can, delta, phys, snap) in [
            (can_x, dx, &mut self.x, snap_x),
            (can_y, dy, &mut self.y, snap_y),
        ] {
            if !can || delta == 0.0 || !phys.overflows() {
                continue;
            }
            let px = to_px(delta, phys.viewport);
            let at_start = phys.offset <= 0.0 && px < 0.0;
            let at_end = phys.offset >= phys.max_scroll && px > 0.0;
            if at_start || at_end {
                continue;
            }
            if let Some(snap_fn) = snap {
                let target = snap_fn(phys.offset + px).clamp(0.0, phys.max_scroll);
                if reduce_motion {
                    phys.set_offset_clamped(target);
                } else {
                    phys.start_spring(target, 0.0, now);
                }
            } else {
                phys.wheel_delta(px, now, reduce_motion);
            }
            handled = true;
        }
        handled
    }

    fn reset_axis_lock(&mut self) {
        self.axis_lock = AxisLock::default();
        self.last_gesture_at = None;
    }

    fn filter_2d_delta(&mut self, dx: f32, dy: f32, now: Instant) -> (f32, f32) {
        if self
            .last_gesture_at
            .is_some_and(|at| now.saturating_duration_since(at) > AXIS_LOCK_IDLE_RESET)
        {
            self.axis_lock = AxisLock::default();
        }
        self.last_gesture_at = Some(now);
        match self.axis_lock {
            AxisLock::Undecided {
                mut acc_x,
                mut acc_y,
            } => {
                acc_x += dx;
                acc_y += dy;
                if acc_x.hypot(acc_y) < AXIS_LOCK_DECIDE_PX {
                    self.axis_lock = AxisLock::Undecided { acc_x, acc_y };
                    return if acc_y.abs() >= acc_x.abs() {
                        (0.0, dy)
                    } else {
                        (dx, 0.0)
                    };
                }
                let major = acc_x.abs().max(acc_y.abs());
                let minor = acc_x.abs().min(acc_y.abs());
                if minor >= major * AXIS_LOCK_DIAGONAL_RATIO {
                    self.axis_lock = AxisLock::Free;
                    (dx, dy)
                } else if acc_y.abs() >= acc_x.abs() {
                    self.axis_lock = AxisLock::LockedVertical { cross_drift: 0.0 };
                    (0.0, dy)
                } else {
                    self.axis_lock = AxisLock::LockedHorizontal { cross_drift: 0.0 };
                    (dx, 0.0)
                }
            }
            AxisLock::LockedVertical { cross_drift } => {
                let next = advance_cross_drift(cross_drift, dx, dy);
                if next.abs() >= AXIS_LOCK_BREAK_PX {
                    self.axis_lock = AxisLock::Free;
                    let excess = next - next.signum() * AXIS_LOCK_BREAK_PX;
                    let clamped = excess.clamp(-dx.abs(), dx.abs());
                    (clamped, dy)
                } else {
                    self.axis_lock = AxisLock::LockedVertical { cross_drift: next };
                    (0.0, dy)
                }
            }
            AxisLock::LockedHorizontal { cross_drift } => {
                let next = advance_cross_drift(cross_drift, dy, dx);
                if next.abs() >= AXIS_LOCK_BREAK_PX {
                    self.axis_lock = AxisLock::Free;
                    let excess = next - next.signum() * AXIS_LOCK_BREAK_PX;
                    let clamped = excess.clamp(-dy.abs(), dy.abs());
                    (dx, clamped)
                } else {
                    self.axis_lock = AxisLock::LockedHorizontal { cross_drift: next };
                    (dx, 0.0)
                }
            }
            AxisLock::Free => (dx, dy),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper for trackpad finger scroll"
    )]
    fn handle_finger(
        &mut self,
        delta: (f32, f32),
        stop: (bool, bool),
        unit: ScrollUnit,
        can: (bool, bool),
        line_height: f32,
        now: Instant,
        reduce_motion: bool,
        snap_x: Option<&dyn Fn(f32) -> f32>,
        snap_y: Option<&dyn Fn(f32) -> f32>,
    ) -> bool {
        let to_px = |d: f32| match unit {
            ScrollUnit::Pixels => d,
            ScrollUnit::Lines => d * line_height,
        };
        let (mut px_x, mut px_y) = (
            if can.0 { to_px(delta.0) } else { 0.0 },
            if can.1 { to_px(delta.1) } else { 0.0 },
        );
        let raw_any = (can.0 && delta.0 != 0.0) || (can.1 && delta.1 != 0.0);
        if can.0 && can.1 && raw_any {
            (px_x, px_y) = self.filter_2d_delta(px_x, px_y, now);
        }

        let mut handled = raw_any;
        for (allowed, px, stopped, phys, snap) in [
            (can.0, px_x, stop.0, &mut self.x, snap_x),
            (can.1, px_y, stop.1, &mut self.y, snap_y),
        ] {
            if !allowed || (px == 0.0 && !stopped) {
                continue;
            }
            if px != 0.0 {
                phys.drag_delta(px, true, now);
            }
            if stopped {
                phys.end_drag(now, reduce_motion, snap);
            }
            handled = true;
        }
        let reset = match self.axis_lock {
            AxisLock::LockedVertical { .. } => stop.1,
            AxisLock::LockedHorizontal { .. } => stop.0,
            AxisLock::Undecided { .. } | AxisLock::Free => stop.0 || stop.1,
        };
        if reset {
            self.reset_axis_lock();
        }
        handled
    }

    fn handle_continuous(
        &mut self,
        dx: f32,
        dy: f32,
        unit: ScrollUnit,
        can_x: bool,
        can_y: bool,
        line_height: f32,
    ) -> bool {
        let mut handled = false;
        for (can, delta, phys) in [(can_x, dx, &mut self.x), (can_y, dy, &mut self.y)] {
            if !can || delta == 0.0 || !phys.overflows() {
                continue;
            }
            let px = match unit {
                ScrollUnit::Pixels => delta,
                ScrollUnit::Lines => delta * line_height,
            };
            phys.set_offset_clamped(phys.offset + px);
            handled = true;
        }
        handled
    }

    /// Starts a touch or stylus drag if this container can scroll along the drag's dominant axis.
    ///
    /// Finger or tip movement `(dx, dy)` in screen space moves content with the finger, so scroll
    /// offset changes by `(-dx, -dy)`.
    pub fn handle_drag_start(
        &mut self,
        dx: f32,
        dy: f32,
        axes: ScrollAxes,
        policy: ScrollPolicy,
        now: Instant,
    ) -> bool {
        let can_x = axes.horizontal() && (policy == ScrollPolicy::Always || self.x.overflows());
        let can_y = axes.vertical() && (policy == ScrollPolicy::Always || self.y.overflows());
        if !can_x && !can_y {
            return false;
        }
        // Catching an active fling always succeeds even with (0, 0).
        if dx == 0.0 && dy == 0.0 {
            self.reset_axis_lock();
            if can_x {
                self.x.begin_drag();
            }
            if can_y {
                self.y.begin_drag();
            }
            self.poke_scrollbar(now);
            return true;
        }
        // Only claim the drag if the gesture has meaningful component along an enabled axis.
        let horiz_dominant = dx.abs() >= dy.abs();
        if horiz_dominant && !can_x {
            return false;
        }
        if !horiz_dominant && !can_y {
            return false;
        }
        self.reset_axis_lock();
        let (step_x, step_y) = if can_x && can_y {
            self.filter_2d_delta(-dx, -dy, now)
        } else {
            (-dx, -dy)
        };
        if can_x {
            self.x.begin_drag();
            if step_x != 0.0 {
                self.x.drag_delta(step_x, true, now);
            }
        }
        if can_y {
            self.y.begin_drag();
            if step_y != 0.0 {
                self.y.drag_delta(step_y, true, now);
            }
        }
        self.poke_scrollbar(now);
        true
    }

    /// Continues a claimed touch or stylus drag with the step `(dx, dy)` since the last event.
    pub fn handle_drag_move(
        &mut self,
        dx: f32,
        dy: f32,
        axes: ScrollAxes,
        policy: ScrollPolicy,
        now: Instant,
    ) {
        let can_x = axes.horizontal() && (policy == ScrollPolicy::Always || self.x.overflows());
        let can_y = axes.vertical() && (policy == ScrollPolicy::Always || self.y.overflows());
        let (step_x, step_y) = if can_x && can_y {
            self.filter_2d_delta(-dx, -dy, now)
        } else {
            (-dx, -dy)
        };
        if can_x && step_x != 0.0 {
            self.x.drag_delta(step_x, true, now);
        }
        if can_y && step_y != 0.0 {
            self.y.drag_delta(step_y, true, now);
        }
        self.poke_scrollbar(now);
    }

    /// Ends a touch or stylus drag and starts kinetic coasting / overscroll spring-back.
    pub fn handle_drag_end(
        &mut self,
        axes: ScrollAxes,
        policy: ScrollPolicy,
        now: Instant,
        reduce_motion: bool,
        snap_x: Option<&dyn Fn(f32) -> f32>,
        snap_y: Option<&dyn Fn(f32) -> f32>,
    ) {
        self.reset_axis_lock();
        if axes.horizontal() && (policy == ScrollPolicy::Always || self.x.overflows()) {
            self.x.end_drag(now, reduce_motion, snap_x);
        }
        if axes.vertical() && (policy == ScrollPolicy::Always || self.y.overflows()) {
            self.y.end_drag(now, reduce_motion, snap_y);
        }
        self.poke_scrollbar(now);
    }

    /// Advances scroll physics and the overlay scrollbar's fade to `now`.
    ///
    /// Moving content shows the scrollbar. Hover, a thumb drag or a finger holding the content
    /// keeps it showing without asking for frames; the event that lets go of it asks for the
    /// next frame. From then, or from when the content stops, the scrollbar holds still for a
    /// moment, which [`ScrollTick::wake_at`] waits out, and then fades.
    pub fn tick(
        &mut self,
        now: Instant,
        scale: f32,
        visibility: ScrollbarVisibility,
    ) -> ScrollTick {
        let prev_x = self.x.offset;
        let prev_y = self.y.offset;
        let anim_x = self.x.tick(now, scale, true);
        let anim_y = self.y.tick(now, scale, true);
        let moved = (self.x.offset - prev_x).abs() > 1e-4 || (self.y.offset - prev_y).abs() > 1e-4;
        let mut tick = ScrollTick {
            moved,
            animating: anim_x || anim_y,
            wake_at: None,
        };
        if visibility != ScrollbarVisibility::Auto {
            return tick;
        }
        let held = matches!(self.x.mode, AxisMode::Dragging { .. })
            || matches!(self.y.mode, AxisMode::Dragging { .. })
            || self.bar_hovered.is_some()
            || self.bar_drag.is_some();
        let released = std::mem::replace(&mut self.bar_held, held) && !held;
        if tick.animating || held || released {
            self.bar_opacity = 1.0;
            self.bar_active_at = Some(now);
        }
        if tick.animating || held {
            return tick;
        }
        let Some(active_at) = self.bar_active_at else {
            return tick;
        };
        let elapsed = now.saturating_duration_since(active_at);
        if elapsed < SCROLLBAR_HOLD {
            self.bar_opacity = 1.0;
            tick.wake_at = Some(active_at + SCROLLBAR_HOLD);
        } else if let Some(fade_elapsed) = elapsed
            .checked_sub(SCROLLBAR_HOLD)
            .filter(|fade| *fade < SCROLLBAR_FADE)
        {
            #[expect(clippy::cast_possible_truncation, reason = "fade ratio is in [0, 1]")]
            let ratio = (fade_elapsed.as_secs_f64() / SCROLLBAR_FADE.as_secs_f64()) as f32;
            self.bar_opacity = (1.0 - ratio).clamp(0.0, 1.0);
            tick.animating = true;
        } else {
            self.bar_opacity = 0.0;
            self.bar_active_at = None;
        }
        tick
    }

    /// Places the scrollbar for `axis` within `viewport`, or returns `None` if that axis does not
    /// overflow. `both_bars` leaves the corner where two scrollbars would meet empty.
    pub fn scrollbar_geometry(
        &self,
        viewport: Bounds,
        axis: Axis,
        both_bars: bool,
    ) -> Option<ScrollbarGeometry> {
        let phys = match axis {
            Axis::Horizontal => &self.x,
            Axis::Vertical => &self.y,
        };
        if !phys.overflows() {
            return None;
        }
        let corner = if both_bars { SCROLLBAR_HIT_WIDTH } else { 0.0 };
        let content = phys.viewport + phys.max_scroll;
        let active =
            self.bar_hovered == Some(axis) || self.bar_drag.is_some_and(|(a, _)| a == axis);
        let thick = if active {
            SCROLLBAR_WIDE
        } else {
            SCROLLBAR_THIN
        };
        let track_thick = SCROLLBAR_WIDE + 2.0 * SCROLLBAR_TRACK_PAD;
        // Along the axis, the track spans the viewport minus margins and the shared corner, and
        // the thumb travels inside it with SCROLLBAR_TRACK_PAD clear at each end.
        let viewport_len = match axis {
            Axis::Vertical => viewport.height,
            Axis::Horizontal => viewport.width,
        };
        let track_len = (viewport_len - 2.0 * SCROLLBAR_MARGIN - corner).max(1.0);
        let travel_len = (track_len - 2.0 * SCROLLBAR_TRACK_PAD).max(1.0);
        let (thumb_start, thumb_len) = thumb_metrics(
            phys.offset,
            phys.max_scroll,
            phys.viewport,
            content,
            travel_len,
        );
        // Across the axis, the thumb keeps its outer edge where the track's padding ends and
        // grows inward when hovered, so the wide thumb sits centered in the track.
        let geometry = match axis {
            Axis::Vertical => {
                let top = viewport.y + SCROLLBAR_MARGIN;
                let outer = viewport.right() - SCROLLBAR_MARGIN;
                ScrollbarGeometry {
                    hit: Bounds::new(
                        viewport.right() - SCROLLBAR_HIT_WIDTH,
                        top,
                        SCROLLBAR_HIT_WIDTH,
                        track_len,
                    ),
                    track: Bounds::new(outer - track_thick, top, track_thick, track_len),
                    thumb: Bounds::new(
                        outer - SCROLLBAR_TRACK_PAD - thick,
                        top + SCROLLBAR_TRACK_PAD + thumb_start,
                        thick,
                        thumb_len,
                    ),
                }
            }
            Axis::Horizontal => {
                let left = viewport.x + SCROLLBAR_MARGIN;
                let outer = viewport.bottom() - SCROLLBAR_MARGIN;
                ScrollbarGeometry {
                    hit: Bounds::new(
                        left,
                        viewport.bottom() - SCROLLBAR_HIT_WIDTH,
                        track_len,
                        SCROLLBAR_HIT_WIDTH,
                    ),
                    track: Bounds::new(left, outer - track_thick, track_len, track_thick),
                    thumb: Bounds::new(
                        left + SCROLLBAR_TRACK_PAD + thumb_start,
                        outer - SCROLLBAR_TRACK_PAD - thick,
                        thumb_len,
                        thick,
                    ),
                }
            }
        };
        Some(geometry)
    }

    /// Paints overlay scrollbars for `axes` into `scene`.
    pub fn paint_scrollbars(
        &self,
        scene: &mut Scene,
        viewport: Bounds,
        theme: &Theme,
        axes: ScrollAxes,
        visibility: ScrollbarVisibility,
    ) {
        if visibility == ScrollbarVisibility::Never {
            return;
        }
        let opacity = match visibility {
            ScrollbarVisibility::Always => 1.0,
            ScrollbarVisibility::Auto => self.bar_opacity,
            ScrollbarVisibility::Never => 0.0,
        };
        if opacity <= 0.005 {
            return;
        }
        let show_v = axes.vertical() && self.y.overflows();
        let show_h = axes.horizontal() && self.x.overflows();
        let both = show_v && show_h;
        for (show, axis) in [(show_v, Axis::Vertical), (show_h, Axis::Horizontal)] {
            if !show {
                continue;
            }
            let Some(ScrollbarGeometry {
                track, mut thumb, ..
            }) = self.scrollbar_geometry(viewport, axis, both)
            else {
                continue;
            };
            let active =
                self.bar_hovered == Some(axis) || self.bar_drag.is_some_and(|(a, _)| a == axis);
            if active {
                let radius = track.width.min(track.height) * 0.5;
                scene.quad(Quad::filled(track, faded(theme.control_fill, opacity)).rounded(radius));
                // The wide thumb is as far from one side of the track as from the other.
                let inside = scene.inset(track, radius, SCROLLBAR_TRACK_PAD);
                thumb = match axis {
                    Axis::Vertical => Bounds {
                        x: inside.x,
                        width: inside.width,
                        ..thumb
                    },
                    Axis::Horizontal => Bounds {
                        y: inside.y,
                        height: inside.height,
                        ..thumb
                    },
                };
            }
            // A solid thumb, part of the way from the panel's tint to the text color.
            let mut panel = theme.panel_fill;
            panel.alpha = 1.0;
            let thumb_fill = faded(
                thornyui::theme::mix(panel, theme.text_primary, if active { 0.65 } else { 0.4 }),
                opacity,
            );
            let radius = thumb.width.min(thumb.height) * 0.5;
            scene.quad(Quad::filled(thumb, thumb_fill).rounded(radius));
        }
    }

    /// Handles a pointer press on the scrollbar track/thumb. Returns `true` if a scrollbar
    /// consumed the press.
    pub fn scrollbar_press(
        &mut self,
        viewport: Bounds,
        axes: ScrollAxes,
        visibility: ScrollbarVisibility,
        position: (f32, f32),
        now: Instant,
        reduce_motion: bool,
    ) -> bool {
        let (x, y) = position;
        if visibility == ScrollbarVisibility::Never {
            return false;
        }
        let show_v = axes.vertical() && self.y.overflows();
        let show_h = axes.horizontal() && self.x.overflows();
        let both = show_v && show_h;
        for (show, axis) in [(show_v, Axis::Vertical), (show_h, Axis::Horizontal)] {
            if !show {
                continue;
            }
            let Some(geometry) = self.scrollbar_geometry(viewport, axis, both) else {
                continue;
            };
            if !geometry.hit.contains(x, y) {
                continue;
            }
            self.poke_scrollbar(now);
            let (pos, thumb_start, thumb_len) = match axis {
                Axis::Vertical => (y, geometry.thumb.y, geometry.thumb.height),
                Axis::Horizontal => (x, geometry.thumb.x, geometry.thumb.width),
            };
            if pos >= thumb_start && pos <= thumb_start + thumb_len {
                self.bar_drag = Some((axis, pos - thumb_start));
            } else {
                // Jump smoothly to center the thumb on the clicked point along the track.
                let (travel_start, travel) = geometry.thumb_travel(axis);
                let ratio = ((pos - travel_start - thumb_len * 0.5) / travel).clamp(0.0, 1.0);
                let phys = match axis {
                    Axis::Vertical => &mut self.y,
                    Axis::Horizontal => &mut self.x,
                };
                let target = ratio * phys.max_scroll;
                phys.wheel_delta(target - phys.offset, now, reduce_motion);
                self.bar_drag = Some((axis, thumb_len * 0.5));
            }
            return true;
        }
        false
    }

    /// Handles pointer motion while hovering or dragging a scrollbar. Returns `(consumed, changed)`.
    pub fn scrollbar_move(
        &mut self,
        viewport: Bounds,
        axes: ScrollAxes,
        visibility: ScrollbarVisibility,
        x: f32,
        y: f32,
        now: Instant,
    ) -> (bool, bool) {
        if visibility == ScrollbarVisibility::Never {
            return (false, false);
        }
        let show_v = axes.vertical() && self.y.overflows();
        let show_h = axes.horizontal() && self.x.overflows();
        let both = show_v && show_h;

        if let Some((axis, grab)) = self.bar_drag {
            if let Some(geometry) = self.scrollbar_geometry(viewport, axis, both) {
                let pos = match axis {
                    Axis::Vertical => y,
                    Axis::Horizontal => x,
                };
                let (travel_start, travel) = geometry.thumb_travel(axis);
                let ratio = ((pos - grab - travel_start) / travel).clamp(0.0, 1.0);
                let phys = match axis {
                    Axis::Vertical => &mut self.y,
                    Axis::Horizontal => &mut self.x,
                };
                let target = ratio * phys.max_scroll;
                phys.set_offset_clamped(target);
                self.poke_scrollbar(now);
            }
            return (true, true);
        }

        let mut hovered = None;
        for (show, axis) in [(show_v, Axis::Vertical), (show_h, Axis::Horizontal)] {
            if show
                && let Some(geometry) = self.scrollbar_geometry(viewport, axis, both)
                && geometry.hit.contains(x, y)
            {
                hovered = Some(axis);
                break;
            }
        }
        let changed = hovered != self.bar_hovered;
        self.bar_hovered = hovered;
        if hovered.is_some() {
            self.poke_scrollbar(now);
        }
        (false, changed)
    }

    /// Ends an active scrollbar thumb drag. Returns `true` if a drag was active.
    pub const fn scrollbar_release(&mut self) -> bool {
        self.bar_drag.take().is_some()
    }

    /// Clears scrollbar hover (e.g. on pointer leave).
    pub fn clear_scrollbar_hover(&mut self) -> bool {
        self.bar_hovered.take().is_some()
    }
}

/// What one [`ScrollState::tick`] found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollTick {
    /// Whether the content moved.
    pub moved: bool,
    /// Whether the content is still moving or the scrollbar is fading, so the next display frame
    /// shows more.
    pub animating: bool,
    /// When the scrollbar, holding still and fully shown, starts to fade. The container asks
    /// for a frame then instead of drawing the same frame until then.
    pub wake_at: Option<Instant>,
}

/// Where one overlay scrollbar sits, in window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarGeometry {
    /// The area that takes hover and presses: [`SCROLLBAR_HIT_WIDTH`] thick, flush with the
    /// viewport edge.
    pub hit: Bounds,
    /// The track painted behind the thumb while the scrollbar is hovered or dragged, inset from
    /// the viewport edge.
    pub track: Bounds,
    /// The thumb, inset inside `track` at both ends and on its outer side.
    pub thumb: Bounds,
}

impl ScrollbarGeometry {
    /// Start and length, along `axis`, of the stretch the thumb's leading edge can move over.
    /// The length is at least 1.
    fn thumb_travel(&self, axis: Axis) -> (f32, f32) {
        let (track_start, track_len, thumb_len) = match axis {
            Axis::Vertical => (self.track.y, self.track.height, self.thumb.height),
            Axis::Horizontal => (self.track.x, self.track.width, self.thumb.width),
        };
        let travel = (track_len - 2.0 * SCROLLBAR_TRACK_PAD - thumb_len).max(1.0);
        (track_start + SCROLLBAR_TRACK_PAD, travel)
    }
}

/// Computes `(thumb_start, thumb_len)` along a track of `track_len`, compressing the thumb when
/// `offset` overscrolls past `0` or `max_scroll`.
fn thumb_metrics(
    offset: f32,
    max_scroll: f32,
    viewport: f32,
    content: f32,
    track_len: f32,
) -> (f32, f32) {
    let ratio = (viewport / content.max(1.0)).clamp(0.0, 1.0);
    let base_len = (track_len * ratio).max(SCROLLBAR_MIN_THUMB).min(track_len);
    let overscroll = if offset < 0.0 {
        -offset
    } else if offset > max_scroll {
        offset - max_scroll
    } else {
        0.0
    };
    let thumb_len = (base_len - overscroll * 0.6)
        .max((SCROLLBAR_MIN_THUMB * 0.5).min(base_len))
        .min(track_len);
    let travel = (track_len - thumb_len).max(0.0);
    let progress = if max_scroll > 0.0 {
        (offset / max_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (progress * travel, thumb_len)
}

/// Helper: standard line height for wheel scrolling from a theme.
pub fn wheel_line_height(theme: &Theme) -> f32 {
    thornyui::geometry::coordinate(theme.line_height(TEXT_CONTROL))
}

/// `color` with its alpha scaled by `level`, from 0 to 1.
fn faded(mut color: Rgba, level: f32) -> Rgba {
    color.alpha *= level.clamp(0.0, 1.0);
    color
}

/// Computes a smooth opaque-ish highlight fill color from the theme accent for text selection.
pub fn selection_fill(theme: &Theme) -> Rgba {
    let mut color = theme.accent;
    color.alpha = 0.35;
    color
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rubber_band_is_monotonic_bounded_and_invertible() {
        let view = 300.0;
        let a = rubber_band(40.0, view);
        let b = rubber_band(200.0, view);
        let c = rubber_band(2000.0, view);
        assert!(a > 0.0 && a < 40.0, "a={a}");
        assert!(b > a && b < 200.0, "b={b}");
        assert!(c > b && c < rubber_limit(view), "c={c}");
        let back = inv_rubber_band(b, view);
        assert!((back - 200.0).abs() < 0.1, "back={back}");
        assert!((rubber_band(-80.0, view) + rubber_band(80.0, view)).abs() < 1e-4);
    }

    #[test]
    fn finger_fling_coasts_smoothly_and_bounces_at_edge() {
        let t0 = Instant::now();
        let mut axis = AxisPhysics::default();
        axis.set_bounds(1000.0, 200.0);
        axis.begin_drag();
        for i in 1..=5 {
            let t = t0 + Duration::from_millis(i * 10);
            axis.drag_delta(20.0, true, t);
        }
        assert!((axis.offset - 100.0).abs() < 0.1);
        let release_t = t0 + Duration::from_millis(55);
        axis.end_drag(release_t, false, None);
        assert!(axis.is_flinging(), "velocity={}", axis.velocity);

        let mid = release_t + Duration::from_millis(120);
        assert!(axis.tick(mid, 1.0, true));
        assert!(
            axis.offset > 150.0,
            "should have coasted forward: {}",
            axis.offset
        );

        // Now fling hard backward into the top edge and verify animated overscroll & spring-back!
        axis.set_offset_clamped(40.0);
        let t1 = release_t + Duration::from_millis(500);
        axis.begin_drag();
        for i in 1..=4 {
            axis.drag_delta(-30.0, true, t1 + Duration::from_millis(i * 8));
        }
        assert!(
            axis.offset < 0.0,
            "dragged into negative overscroll: {}",
            axis.offset
        );
        let lift = t1 + Duration::from_millis(36);
        axis.end_drag(lift, false, None);
        assert!(axis.is_animating());

        // Mid-spring it moves back toward 0, and after 1s it settles cleanly at 0.
        let mut t = lift;
        for _ in 0..80 {
            t += Duration::from_millis(16);
            if !axis.tick(t, 1.0, true) {
                break;
            }
        }
        assert!(
            !axis.is_animating(),
            "spring should settle: offset={}",
            axis.offset
        );
        assert!(
            axis.offset.abs() < 0.01,
            "settled at 0, got {}",
            axis.offset
        );
    }

    /// A quick outward flick released deep in overscroll must not push the content further out
    /// than the rubber band was moving it at the moment of release.
    #[test]
    fn outward_flick_release_in_overscroll_does_not_jump() {
        let t0 = Instant::now();
        for viewport in [200.0, 600.0, 2000.0] {
            for flick in [5.0, 20.0, 60.0] {
                for (start, pull_steps) in [(-1.0_f32, 1), (1.0, 1), (-1.0, 40), (1.0, 40)] {
                    let mut axis = AxisPhysics::default();
                    axis.set_bounds(viewport * 3.0, viewport);
                    if start > 0.0 {
                        axis.set_offset_clamped(axis.max_scroll);
                    }
                    axis.begin_drag();
                    let mut t = t0;
                    for _ in 0..pull_steps {
                        t += Duration::from_millis(8);
                        axis.drag_delta(start * 15.0, true, t);
                    }
                    for _ in 0..5 {
                        t += Duration::from_millis(8);
                        axis.drag_delta(start * flick, true, t);
                    }
                    let edge = if start > 0.0 { axis.max_scroll } else { 0.0 };
                    let released = (axis.offset - edge).abs();
                    // What the rubber band would show after one more frame of the same hand speed.
                    let next =
                        rubber_band(inv_rubber_band(released, viewport) + flick * 2.0, viewport);
                    axis.end_drag(t, false, None);
                    let mut peak = released;
                    let mut now = t;
                    while axis.tick(now, 1.0, true) {
                        now += Duration::from_millis(1);
                        peak = peak.max((axis.offset - edge).abs());
                    }
                    assert!(
                        peak <= next.max(released) + 0.01 && peak < rubber_limit(viewport),
                        "viewport {viewport}, flick {flick}, side {start}, pull {pull_steps}: released at \
                         {released}, peaked at {peak}, rubber band would reach {next}"
                    );
                    assert!(
                        (axis.offset - edge).abs() < 1e-3,
                        "settled at {}",
                        axis.offset
                    );
                }
            }
        }
    }

    #[test]
    fn wheel_scroll_is_smooth_and_never_overscrolls() {
        let t0 = Instant::now();
        let mut axis = AxisPhysics::default();
        axis.set_bounds(500.0, 200.0);
        // Wheel upward at offset 0 stays clamped at 0.
        axis.wheel_delta(-100.0, t0, false);
        axis.tick(t0 + Duration::from_millis(16), 1.0, false);
        assert!(axis.offset >= 0.0);

        // Wheel downward eases smoothly toward target (not instant teleport).
        axis.wheel_delta(120.0, t0, false);
        assert!(axis.is_animating());
        axis.tick(t0 + Duration::from_millis(16), 1.0, false);
        assert!(
            axis.offset > 10.0 && axis.offset < 110.0,
            "smooth intermediate position: {}",
            axis.offset
        );
        let mut t = t0 + Duration::from_millis(16);
        for _ in 0..60 {
            t += Duration::from_millis(16);
            if !axis.tick(t, 1.0, false) {
                break;
            }
        }
        assert!(
            (axis.offset - 120.0).abs() < 0.5,
            "settled at target: {}",
            axis.offset
        );

        // Wheel past max_scroll clamps at max_scroll (300.0) without overscrolling.
        axis.wheel_delta(500.0, t, false);
        for _ in 0..60 {
            t += Duration::from_millis(16);
            axis.tick(t, 1.0, false);
            assert!(
                axis.offset <= 300.0 + 1e-3,
                "wheel never overscrolls: {}",
                axis.offset
            );
        }
        assert!((axis.offset - 300.0).abs() < 0.5);
    }

    #[test]
    fn overscroll_stays_within_a_fraction_of_the_viewport() {
        for view in [100.0, 300.0, 600.0, 1400.0] {
            let limit = rubber_limit(view);
            assert!(
                limit <= view * 0.5 && limit <= RUBBER_LIMIT_RANGE.1,
                "limit={limit}"
            );
            assert!(rubber_band(1.0e6, view) < limit);
        }
        // A pull that stays short of the limit shows less than the edge's slope would, but more
        // than half of it.
        let pull = 100.0;
        assert!(pull * RUBBER_COEFF < rubber_limit(600.0));
        let shown = rubber_band(pull, 600.0);
        assert!(
            shown < pull * RUBBER_COEFF && shown > pull * RUBBER_COEFF / 2.0,
            "shown={shown}"
        );
    }

    #[test]
    fn wheel_step_finishes_after_its_duration() {
        let t0 = Instant::now();
        let mut axis = AxisPhysics::default();
        axis.set_bounds(2000.0, 400.0);
        axis.wheel_delta(60.0, t0, false);
        let early = t0 + Duration::from_secs_f64(WHEEL_DURATION_S / 4.0);
        assert!(axis.tick(early, 1.0, false));
        assert!(
            axis.offset > 60.0 * 0.5,
            "front-loaded ease: {}",
            axis.offset
        );
        let end = t0 + Duration::from_secs_f64(WHEEL_DURATION_S);
        assert!(!axis.tick(end, 1.0, false));
        assert!((axis.offset - 60.0).abs() < 1e-4, "offset={}", axis.offset);
    }

    #[test]
    fn rapid_wheel_steps_keep_moving_forward() {
        let t0 = Instant::now();
        let mut axis = AxisPhysics::default();
        axis.set_bounds(4000.0, 400.0);
        let mut t = t0;
        let mut last = 0.0;
        for step in 0..12 {
            if step % 2 == 0 {
                axis.wheel_delta(60.0, t, false);
            }
            t += Duration::from_millis(16);
            axis.tick(t, 1.0, false);
            assert!(
                axis.offset >= last,
                "moved backwards: {last} -> {}",
                axis.offset
            );
            last = axis.offset;
        }
        t += Duration::from_secs_f64(WHEEL_DURATION_S);
        assert!(!axis.tick(t, 1.0, false));
        assert!((axis.offset - 360.0).abs() < 1e-3, "offset={}", axis.offset);
    }

    #[test]
    fn coasting_into_boundary_overscrolls_and_springs_back() {
        let t0 = Instant::now();
        let mut axis = AxisPhysics::default();
        axis.set_bounds(400.0, 200.0);
        axis.set_offset_clamped(50.0);
        // Launch a fast upward coast straight toward edge 0.
        axis.mode = AxisMode::Coasting {
            start_at: t0,
            start_offset: 50.0,
            start_velocity: -2500.0,
        };
        let mut saw_overscroll = false;
        let mut peak = 0.0_f32;
        let mut t = t0;
        for _ in 0..100 {
            t += Duration::from_millis(16);
            let active = axis.tick(t, 1.0, true);
            if axis.offset < -2.0 {
                saw_overscroll = true;
            }
            peak = peak.max(-axis.offset);
            if !active {
                break;
            }
        }
        assert!(
            saw_overscroll,
            "high-speed coast into boundary should visibly bounce"
        );
        assert!(
            peak <= rubber_limit(200.0) * 0.25 + 0.5,
            "bounce stays small: {peak}"
        );
        assert!(!axis.is_animating());
        assert!(
            axis.offset.abs() < 0.01,
            "settled cleanly at 0: {}",
            axis.offset
        );
    }

    #[test]
    fn scrollbar_thumb_compresses_on_overscroll() {
        let (_, normal) = thumb_metrics(0.0, 600.0, 200.0, 800.0, 200.0);
        let (start, squished) = thumb_metrics(-40.0, 600.0, 200.0, 800.0, 200.0);
        assert!(squished < normal, "normal={normal}, squished={squished}");
        assert!(start.abs() < 1e-4);
    }

    #[test]
    fn hovered_scrollbar_thumb_sits_inside_its_track_with_even_gaps() {
        let viewport = Bounds::new(10.0, 20.0, 300.0, 200.0);
        let mut state = ScrollState::default();
        state.set_bounds(900.0, 800.0, viewport.width, viewport.height);
        for axis in [Axis::Vertical, Axis::Horizontal] {
            state.bar_hovered = Some(axis);
            for offset in [-30.0, 0.0, 300.0, 600.0, 650.0] {
                match axis {
                    Axis::Vertical => state.y.offset = offset,
                    Axis::Horizontal => state.x.offset = offset,
                }
                let g = state
                    .scrollbar_geometry(viewport, axis, true)
                    .expect("axis overflows");
                // Gaps between thumb and track: (leading end, trailing end, inner side, outer side).
                let (lead, trail, inner, outer, edge_gap) = match axis {
                    Axis::Vertical => (
                        g.thumb.y - g.track.y,
                        g.track.bottom() - g.thumb.bottom(),
                        g.thumb.x - g.track.x,
                        g.track.right() - g.thumb.right(),
                        viewport.right() - g.track.right(),
                    ),
                    Axis::Horizontal => (
                        g.thumb.x - g.track.x,
                        g.track.right() - g.thumb.right(),
                        g.thumb.y - g.track.y,
                        g.track.bottom() - g.thumb.bottom(),
                        viewport.bottom() - g.track.bottom(),
                    ),
                };
                let ctx = format!("{axis:?} at {offset}: {g:?}");
                assert!(lead >= SCROLLBAR_TRACK_PAD - 1e-3, "lead {lead}, {ctx}");
                assert!(trail >= SCROLLBAR_TRACK_PAD - 1e-3, "trail {trail}, {ctx}");
                assert!(
                    (inner - outer).abs() < 1e-3,
                    "inner {inner} outer {outer}, {ctx}"
                );
                assert!(
                    (edge_gap - SCROLLBAR_MARGIN).abs() < 1e-3,
                    "edge {edge_gap}, {ctx}"
                );
                assert!(
                    g.hit.x <= g.track.x
                        && g.hit.y <= g.track.y
                        && g.hit.right() >= g.track.right()
                        && g.hit.bottom() >= g.track.bottom(),
                    "track inside hit area, {ctx}"
                );
            }
        }
    }

    #[test]
    fn axis_lock_holds_single_direction_until_strong_sideways_force() {
        let mut state = ScrollState::default();
        state.set_bounds(1200.0, 1200.0, 300.0, 300.0);
        let t0 = Instant::now();
        let scroll = |dx, dy, stop_x, stop_y| ScrollEvent {
            x: 100.0,
            y: 100.0,
            delta_x: dx,
            delta_y: dy,
            unit: ScrollUnit::Pixels,
            source: ScrollSource::Finger,
            stop_x,
            stop_y,
            time_ms: 0,
        };

        // 1. Vertical scroll with ~20% sideways jitter stays strictly locked vertically.
        let mut t = t0;
        for _ in 0..16 {
            t += Duration::from_millis(12);
            state.handle_scroll(
                &scroll(4.0, 20.0, false, false),
                ScrollAxes::Both,
                ScrollPolicy::OverflowOnly,
                20.0,
                t,
                false,
                None,
                None,
            );
        }
        assert!(state.y.offset > 250.0);
        assert!(state.x.offset.abs() < 1e-4);

        // 2. Modest sideways twitch (< 48 px) stays locked vertically.
        for _ in 0..2 {
            t += Duration::from_millis(12);
            state.handle_scroll(
                &scroll(10.0, 0.0, false, false),
                ScrollAxes::Both,
                ScrollPolicy::OverflowOnly,
                20.0,
                t,
                false,
                None,
                None,
            );
        }
        assert!(state.x.offset.abs() < 1e-4);

        // 3. Strong deliberate sideways force (> 48 px) breaks smoothly into 2D without jump.
        for _ in 0..5 {
            t += Duration::from_millis(12);
            state.handle_scroll(
                &scroll(14.0, 2.0, false, false),
                ScrollAxes::Both,
                ScrollPolicy::OverflowOnly,
                20.0,
                t,
                false,
                None,
                None,
            );
        }
        assert!(state.x.offset > 10.0 && state.x.offset < 60.0);

        // 4. Subsequent diagonal motion scrolls both axes freely until fingers lift.
        let (x_before, y_before) = (state.x.offset, state.y.offset);
        t += Duration::from_millis(12);
        state.handle_scroll(
            &scroll(10.0, 10.0, false, false),
            ScrollAxes::Both,
            ScrollPolicy::OverflowOnly,
            20.0,
            t,
            false,
            None,
            None,
        );
        assert!((state.x.offset - (x_before + 10.0)).abs() < 1e-3);
        assert!((state.y.offset - (y_before + 10.0)).abs() < 1e-3);

        // 5. Ending the gesture resets the lock so a fresh horizontal swipe locks horizontally.
        t += Duration::from_millis(12);
        state.handle_scroll(
            &scroll(0.0, 0.0, true, true),
            ScrollAxes::Both,
            ScrollPolicy::OverflowOnly,
            20.0,
            t,
            true,
            None,
            None,
        );
        let y_after_stop = state.y.offset;
        for _ in 0..8 {
            t += Duration::from_millis(12);
            state.handle_scroll(
                &scroll(20.0, 3.0, false, false),
                ScrollAxes::Both,
                ScrollPolicy::OverflowOnly,
                20.0,
                t,
                false,
                None,
                None,
            );
        }
        assert!((state.y.offset - y_after_stop).abs() < 1e-4);
    }
}
