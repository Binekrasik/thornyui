//! Easing curves, springs, keyframes and values that animate toward a target.
//!
//! Everything here is evaluated in closed form from the instant an animation started, so motion
//! is the same at any frame rate and repeatable in tests. Nothing owns a clock: callers pass the
//! frame's [`Instant`].
//!
//! - [`Easing`] maps a timed animation's progress to its output: the CSS curves
//!   (`cubic-bezier()`, `steps()`, `linear()` stops and the named `ease` curves) and the
//!   familiar in, out and in-out family from sine to bounce.
//! - [`Spring`] is a damped harmonic oscillator. It has no fixed duration and keeps the velocity
//!   it is handed, which makes it the right curve for anything a user can interrupt.
//! - [`Transition`] says how a value moves when its target changes: instantly, timed with an
//!   easing, or on a spring, optionally after a delay.
//! - [`Animated`] holds a value of any [`Animatable`] type that moves toward its target.
//!   Retargeting never jumps: timed motion blends additively, so each change eases out from
//!   where the value is, and springs carry their velocity into the new target. Motion that is
//!   already running also survives the target moving without animation, so a value can follow a
//!   finger exactly while an earlier animation settles on top of it.
//! - [`Keyframes`] is a timeline through several values, with iterations and directions as in
//!   CSS animations, sampled by time or by a progress such as a scroll position.
use crate::{Bounds, Corners, Rgba};
use std::{
    fmt,
    ops::{Add, Mul, Sub},
    sync::Arc,
    time::{Duration, Instant},
};

/// The longest a spring is assumed to take to settle, for springs with almost no damping.
const MAX_SETTLE_S: f64 = 60.0;

/// How many additive layers an [`Animated`] value keeps before it folds them into one.
const MAX_LAYERS: usize = 16;

// Easing.

/// A cubic Bézier timing curve from `(0, 0)` to `(1, 1)` with control points `(x1, y1)` and
/// `(x2, y2)`, as CSS `cubic-bezier()` defines it. The control points' `x` lie in `0..=1`; their
/// `y` may leave that range for curves that overshoot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicBezier {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
}

impl CubicBezier {
    /// A curve with control points `(x1, y1)` and `(x2, y2)`; `x1` and `x2` are clamped to
    /// `0..=1` so the curve stays a function of time.
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self {
            x1: x1.clamp(0.0, 1.0),
            y1,
            x2: x2.clamp(0.0, 1.0),
            y2,
        }
    }

    /// The control points as `[x1, y1, x2, y2]`.
    pub const fn points(self) -> [f32; 4] {
        [self.x1, self.y1, self.x2, self.y2]
    }

    /// The curve's output at input progress `x` in `0..=1`.
    pub fn y_at(self, x: f32) -> f32 {
        let x = f64::from(x.clamp(0.0, 1.0));
        let (x1, x2) = (f64::from(self.x1), f64::from(self.x2));
        let (y1, y2) = (f64::from(self.y1), f64::from(self.y2));
        let t = solve_bezier_t(x, x1, x2);
        narrow(bezier(t, y1, y2))
    }
}

/// One coordinate of a cubic Bézier from 0 to 1 through `p1` and `p2`, at parameter `t`.
fn bezier(t: f64, p1: f64, p2: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t
}

/// The derivative of [`bezier`] with respect to `t`.
fn bezier_slope(t: f64, p1: f64, p2: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * u * u * p1 + 6.0 * u * t * (p2 - p1) + 3.0 * t * t * (1.0 - p2)
}

/// The parameter at which the curve's `x` coordinate is `x`: Newton's method from a linear
/// guess, then bisection if it strays or stalls. The `x` coordinate only grows with `t`
/// because both control points' `x` lie in `0..=1`.
fn solve_bezier_t(x: f64, x1: f64, x2: f64) -> f64 {
    let mut t = x;
    for _ in 0..8 {
        let error = bezier(t, x1, x2) - x;
        if error.abs() < 1e-9 {
            return t;
        }
        let slope = bezier_slope(t, x1, x2);
        if slope.abs() < 1e-9 {
            break;
        }
        t -= error / slope;
        if !(0.0..=1.0).contains(&t) {
            break;
        }
    }
    let (mut low, mut high) = (0.0, 1.0);
    t = x;
    for _ in 0..60 {
        let value = bezier(t, x1, x2);
        if (value - x).abs() < 1e-9 {
            break;
        }
        if value < x {
            low = t;
        } else {
            high = t;
        }
        t = f64::midpoint(low, high);
    }
    t
}

/// Where the jumps of a [`Easing::Steps`] curve fall, as in CSS `steps()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StepPosition {
    /// The first jump happens at the start, so the output never rests at 0.
    JumpStart,
    /// The last jump happens at the end, so the output never rests at 1 before it ends.
    #[default]
    JumpEnd,
    /// No jump at either end: the output rests at both 0 and 1.
    JumpNone,
    /// Jumps at both ends.
    JumpBoth,
}

/// A family of easing curves, used through [`Easing::In`], [`Easing::Out`] and
/// [`Easing::InOut`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Curve {
    /// A quarter sine wave.
    Sine,
    /// Progress squared.
    Quad,
    /// Progress cubed.
    Cubic,
    /// Progress to the fourth power.
    Quart,
    /// Progress to the fifth power.
    Quint,
    /// Exponential, 2 to the power of `10 × (progress − 1)`.
    Expo,
    /// A quarter circle.
    Circ,
    /// Pulls back a little before it moves.
    Back,
    /// Winds up like a plucked string.
    Elastic,
    /// Bounces off the start like a dropped ball.
    Bounce,
}

impl Curve {
    /// The curve easing in: slow at the start.
    fn ease_in(self, x: f64) -> f64 {
        use std::f64::consts::PI;
        const BACK: f64 = 1.701_58;
        match self {
            Self::Sine => 1.0 - (x * PI / 2.0).cos(),
            Self::Quad => x * x,
            Self::Cubic => x * x * x,
            Self::Quart => x.powi(4),
            Self::Quint => x.powi(5),
            Self::Expo => {
                if x <= 0.0 {
                    0.0
                } else {
                    2f64.powf(10.0 * x - 10.0)
                }
            }
            Self::Circ => 1.0 - (1.0 - x * x).max(0.0).sqrt(),
            Self::Back => (BACK + 1.0) * x * x * x - BACK * x * x,
            Self::Elastic => {
                if x <= 0.0 {
                    0.0
                } else if x >= 1.0 {
                    1.0
                } else {
                    -(2f64.powf(10.0 * x - 10.0)) * ((10.0 * x - 10.75) * (2.0 * PI / 3.0)).sin()
                }
            }
            Self::Bounce => 1.0 - bounce_out(1.0 - x),
        }
    }
}

/// The classic bounce easing out: four parabolic hops of shrinking height.
fn bounce_out(x: f64) -> f64 {
    const N: f64 = 7.5625;
    const D: f64 = 2.75;
    if x < 1.0 / D {
        N * x * x
    } else if x < 2.0 / D {
        let x = x - 1.5 / D;
        N * x * x + 0.75
    } else if x < 2.5 / D {
        let x = x - 2.25 / D;
        N * x * x + 0.9375
    } else {
        let x = x - 2.625 / D;
        N * x * x + 0.984_375
    }
}

/// One point of an [`Easing::Linear`] curve: the output at an input progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    /// Input progress, from 0 to 1.
    pub input: f32,
    /// The curve's output there; it may leave `0..=1`.
    pub output: f32,
}

/// How a timed animation's progress, from 0 to 1, maps to its output.
///
/// Outputs start at 0 and end at 1 but may leave that range in between, for curves that
/// overshoot.
#[derive(Clone, PartialEq)]
pub enum Easing {
    /// Output equals progress.
    Identity,
    /// A cubic Bézier curve, as CSS `cubic-bezier()`.
    CubicBezier(CubicBezier),
    /// Holds still between equal jumps, as CSS `steps()`.
    Steps {
        /// How many intervals the progress is cut into, at least 1.
        count: u32,
        /// Where the jumps fall.
        position: StepPosition,
    },
    /// Straight lines through stops ordered by input, as CSS `linear()`. Before the first stop
    /// and after the last the output holds. Build it with [`Easing::linear`].
    Linear(Arc<[Stop]>),
    /// The curve family easing in: slow at the start, fast at the end.
    In(Curve),
    /// The curve family easing out: fast at the start, slow at the end.
    Out(Curve),
    /// The curve family easing in for the first half and out for the second.
    InOut(Curve),
}

impl fmt::Debug for Easing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity => f.write_str("Identity"),
            Self::CubicBezier(curve) => {
                let [x1, y1, x2, y2] = curve.points();
                write!(f, "CubicBezier({x1}, {y1}, {x2}, {y2})")
            }
            Self::Steps { count, position } => write!(f, "Steps({count}, {position:?})"),
            Self::Linear(stops) => f.debug_tuple("Linear").field(&&stops[..]).finish(),
            Self::In(curve) => write!(f, "In({curve:?})"),
            Self::Out(curve) => write!(f, "Out({curve:?})"),
            Self::InOut(curve) => write!(f, "InOut({curve:?})"),
        }
    }
}

impl Default for Easing {
    fn default() -> Self {
        Self::EASE
    }
}

impl Easing {
    /// CSS `ease`: a gentle start and a long, soft landing. The default.
    pub const EASE: Self = Self::CubicBezier(CubicBezier::new(0.25, 0.1, 0.25, 1.0));
    /// CSS `ease-in`: accelerates from rest.
    pub const EASE_IN: Self = Self::CubicBezier(CubicBezier::new(0.42, 0.0, 1.0, 1.0));
    /// CSS `ease-out`: decelerates to rest.
    pub const EASE_OUT: Self = Self::CubicBezier(CubicBezier::new(0.0, 0.0, 0.58, 1.0));
    /// CSS `ease-in-out`: accelerates, then decelerates.
    pub const EASE_IN_OUT: Self = Self::CubicBezier(CubicBezier::new(0.42, 0.0, 0.58, 1.0));
    /// A quick start that settles slowly, for things that move on screen: Material's standard
    /// curve.
    pub const STANDARD: Self = Self::CubicBezier(CubicBezier::new(0.2, 0.0, 0.0, 1.0));
    /// A fast entrance that lands softly: Material's emphasized decelerate curve.
    pub const DECELERATE: Self = Self::CubicBezier(CubicBezier::new(0.05, 0.7, 0.1, 1.0));
    /// A slow start that leaves quickly, for things that exit: Material's emphasized
    /// accelerate curve.
    pub const ACCELERATE: Self = Self::CubicBezier(CubicBezier::new(0.3, 0.0, 0.8, 0.15));

    /// A cubic Bézier curve; see [`CubicBezier::new`].
    pub const fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self::CubicBezier(CubicBezier::new(x1, y1, x2, y2))
    }

    /// `count` equal jumps placed as `position` says; a count of zero counts as one.
    pub const fn steps(count: u32, position: StepPosition) -> Self {
        Self::Steps {
            count: if count == 0 { 1 } else { count },
            position,
        }
    }

    /// Straight lines through `(input, output)` stops, as CSS `linear()`. Inputs that are not
    /// finite are dropped, the rest are clamped to `0..=1` and to at least the input before
    /// them, so the stops stay in order. With no stops the curve is the identity.
    pub fn linear(stops: impl IntoIterator<Item = (f32, f32)>) -> Self {
        let mut previous = 0.0_f32;
        let stops: Vec<Stop> = stops
            .into_iter()
            .filter(|(input, output)| input.is_finite() && output.is_finite())
            .map(|(input, output)| {
                previous = input.clamp(previous, 1.0);
                Stop {
                    input: previous,
                    output,
                }
            })
            .collect();
        if stops.is_empty() {
            Self::Identity
        } else {
            Self::Linear(stops.into())
        }
    }

    /// The output at `progress`, which is clamped to `0..=1`.
    pub fn apply(&self, progress: f32) -> f32 {
        let progress = if progress.is_nan() {
            0.0
        } else {
            progress.clamp(0.0, 1.0)
        };
        match self {
            Self::Identity => progress,
            Self::CubicBezier(curve) => curve.y_at(progress),
            Self::Steps { count, position } => steps(progress, *count, *position),
            Self::Linear(stops) => linear_stops(stops, progress),
            Self::In(curve) => narrow(curve.ease_in(f64::from(progress))),
            Self::Out(curve) => narrow(1.0 - curve.ease_in(1.0 - f64::from(progress))),
            Self::InOut(curve) => {
                let x = f64::from(progress);
                narrow(if x < 0.5 {
                    curve.ease_in(2.0 * x) / 2.0
                } else {
                    1.0 - curve.ease_in(2.0 - 2.0 * x) / 2.0
                })
            }
        }
    }

    /// The slope of the curve at `progress`: output per unit of progress, estimated from
    /// nearby outputs. Steps have no slope.
    pub fn slope(&self, progress: f32) -> f32 {
        const H: f32 = 1e-3;
        if matches!(self, Self::Steps { .. }) {
            return 0.0;
        }
        let low = (progress - H).max(0.0);
        let high = (progress + H).min(1.0);
        if high <= low {
            return 0.0;
        }
        (self.apply(high) - self.apply(low)) / (high - low)
    }
}

/// CSS `steps()` at `progress` in `0..=1`.
fn steps(progress: f32, count: u32, position: StepPosition) -> f32 {
    let count_f = f64::from(count.max(1));
    let x = f64::from(progress);
    let mut step = (x * count_f).floor();
    if matches!(position, StepPosition::JumpStart | StepPosition::JumpBoth) {
        step += 1.0;
    }
    let jumps = match position {
        StepPosition::JumpStart | StepPosition::JumpEnd => count_f,
        StepPosition::JumpNone => (count_f - 1.0).max(1.0),
        StepPosition::JumpBoth => count_f + 1.0,
    };
    narrow((step / jumps).clamp(0.0, 1.0))
}

/// CSS `linear()` at `progress`, through `stops` sorted by input.
fn linear_stops(stops: &[Stop], progress: f32) -> f32 {
    let Some(first) = stops.first() else {
        return progress;
    };
    if progress <= first.input {
        return first.output;
    }
    for pair in stops.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if progress <= b.input {
            let span = b.input - a.input;
            if span <= f32::EPSILON {
                return b.output;
            }
            return a.output + (b.output - a.output) * (progress - a.input) / span;
        }
    }
    stops.last().map_or(progress, |last| last.output)
}

/// Narrows an animation value to `f32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "animation values are offsets, colors and progress, far inside f32's range"
)]
const fn narrow(value: f64) -> f32 {
    value as f32
}

// Springs.

/// A damped spring that pulls a value toward its target.
///
/// A spring has no fixed duration: it moves until it settles, and it keeps the velocity it
/// starts with, so a spring that takes over from a fling or an interrupted animation continues
/// the motion without a kink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    /// How hard the spring pulls per unit of displacement.
    pub stiffness: f32,
    /// How much the spring resists velocity. Critical damping, `2 × √(stiffness × mass)`, settles
    /// fastest without overshooting; less bounces.
    pub damping: f32,
    /// The mass on the spring.
    pub mass: f32,
}

impl Default for Spring {
    fn default() -> Self {
        Self::SMOOTH
    }
}

impl Spring {
    /// No bounce and a half-second response, for most motion.
    pub const SMOOTH: Self = Self::from_response(0.5, 1.0);
    /// A quick response with a hint of bounce, for small, frequent changes.
    pub const SNAPPY: Self = Self::from_response(0.3, 0.85);
    /// A visible bounce, for playful motion.
    pub const BOUNCY: Self = Self::from_response(0.5, 0.6);
    /// A slow, soft response without bounce.
    pub const GENTLE: Self = Self::from_response(0.8, 1.0);

    /// A spring from its physical constants. Values that are not finite and positive become 1,
    /// except damping, which may be zero for a spring that never settles.
    pub const fn new(stiffness: f32, damping: f32, mass: f32) -> Self {
        const fn positive(value: f32) -> f32 {
            if value.is_finite() && value > 0.0 {
                value
            } else {
                1.0
            }
        }
        Self {
            stiffness: positive(stiffness),
            damping: if damping.is_finite() && damping >= 0.0 {
                damping
            } else {
                1.0
            },
            mass: positive(mass),
        }
    }

    /// A spring of unit mass described by how it feels: `response` is the period in seconds the
    /// spring would oscillate with if it had no damping, and `damping_ratio` is 1 for no bounce
    /// and less for more bounce. This is how `SwiftUI` describes springs.
    pub const fn from_response(response: f32, damping_ratio: f32) -> Self {
        let response = if response.is_finite() && response > 0.0 {
            response
        } else {
            0.5
        };
        let ratio = if damping_ratio.is_finite() && damping_ratio >= 0.0 {
            damping_ratio
        } else {
            1.0
        };
        let omega = 2.0 * std::f32::consts::PI / response;
        Self::new(omega * omega, 2.0 * ratio * omega, 1.0)
    }

    /// The damping as a share of critical damping: 1 settles without overshoot, below 1 bounces
    /// and above 1 creeps.
    pub fn damping_ratio(self) -> f32 {
        self.damping / (2.0 * (self.stiffness * self.mass).sqrt())
    }

    /// The angular frequency the spring would oscillate with undamped, in radians per second.
    fn omega(self) -> f64 {
        (f64::from(self.stiffness) / f64::from(self.mass)).sqrt()
    }

    /// The displacement from the target and the velocity `t` seconds after the spring started at
    /// displacement `x0` with velocity `v0`.
    pub fn state(self, x0: f32, v0: f32, t: f32) -> (f32, f32) {
        let k = self.coefficients(f64::from(t.max(0.0)));
        let (x0, v0) = (f64::from(x0), f64::from(v0));
        (
            narrow(k.x_from_x * x0 + k.x_from_v * v0),
            narrow(k.v_from_x * x0 + k.v_from_v * v0),
        )
    }

    /// The motion is linear in the starting displacement and velocity; these are its weights
    /// `t` seconds in, the same for every component of a vector.
    fn coefficients(self, t: f64) -> SpringCoefficients {
        let omega = self.omega();
        let zeta = f64::from(self.damping_ratio());
        if (zeta - 1.0).abs() < 1e-4 {
            let decay = (-omega * t).exp();
            SpringCoefficients {
                x_from_x: (1.0 + omega * t) * decay,
                x_from_v: t * decay,
                v_from_x: -omega * omega * t * decay,
                v_from_v: (1.0 - omega * t) * decay,
            }
        } else if zeta < 1.0 {
            let a = zeta * omega;
            let wd = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-a * t).exp();
            let (sin, cos) = (wd * t).sin_cos();
            SpringCoefficients {
                x_from_x: decay * (cos + a / wd * sin),
                x_from_v: decay * sin / wd,
                v_from_x: -decay * omega * omega / wd * sin,
                v_from_v: decay * (cos - a / wd * sin),
            }
        } else {
            let root = (zeta * zeta - 1.0).sqrt();
            let (r1, r2) = (-omega * (zeta - root), -omega * (zeta + root));
            let (e1, e2) = ((r1 * t).exp(), (r2 * t).exp());
            let span = r2 - r1;
            // x = c1 e1 + c2 e2 with c2 = (v0 - r1 x0) / span and c1 = x0 - c2.
            SpringCoefficients {
                x_from_x: e1 + r1 * (e1 - e2) / span,
                x_from_v: (e2 - e1) / span,
                v_from_x: r1 * e1 + r1 * (r1 * e1 - r2 * e2) / span,
                v_from_v: (r2 * e2 - r1 * e1) / span,
            }
        }
    }

    /// How long, in seconds, until a spring that starts with displacements no larger than
    /// `displacement` and velocities no larger than `velocity` stays within `tolerance` of its
    /// target and moves slower than `tolerance` times its natural frequency per second.
    pub fn settle_time(self, displacement: f32, velocity: f32, tolerance: f32) -> f32 {
        narrow(self.settle_seconds(
            f64::from(displacement.abs()),
            f64::from(velocity.abs()),
            f64::from(tolerance.max(1e-9)),
        ))
    }

    fn settle_seconds(self, x: f64, v: f64, tolerance: f64) -> f64 {
        if x <= tolerance * 1e-3 && v <= tolerance * 1e-3 {
            return 0.0;
        }
        let omega = self.omega();
        let zeta = f64::from(self.damping_ratio());
        if zeta <= 0.0 {
            return MAX_SETTLE_S;
        }
        // An upper bound on max(|displacement|, |velocity| / omega) at time t, falling for
        // every t past 1 / omega.
        let envelope = |t: f64| -> f64 {
            if (zeta - 1.0).abs() < 1e-4 {
                let w = v + omega * x;
                ((x + w * t) * (-omega * t).exp())
                    .max((v + omega * w * t) * (-omega * t).exp() / omega)
            } else if zeta < 1.0 {
                let a = zeta * omega;
                let wd = omega * (1.0 - zeta * zeta).sqrt();
                let decay = (-a * t).exp();
                (decay * (x + (v + a * x) / wd))
                    .max(decay * (v + (a * v + omega * omega * x) / wd) / omega)
            } else {
                let root = (zeta * zeta - 1.0).sqrt();
                let (r1, r2) = (-omega * (zeta - root), -omega * (zeta + root));
                let c2 = (v + r1.abs() * x) / (r2 - r1).abs();
                let c1 = x + c2;
                (c1 + c2) * (r1 * t).exp() * (1.0 + r2.abs() / omega)
            }
        };
        let low = 1.0 / omega;
        if envelope(low) < tolerance {
            return low;
        }
        let mut high = low * 2.0;
        while envelope(high) >= tolerance {
            high *= 2.0;
            if high >= MAX_SETTLE_S {
                return MAX_SETTLE_S;
            }
        }
        let mut low = low;
        for _ in 0..40 {
            let middle = f64::midpoint(low, high);
            if envelope(middle) < tolerance {
                high = middle;
            } else {
                low = middle;
            }
        }
        high
    }
}

/// The weights of a spring's starting displacement and velocity at one instant.
#[derive(Clone, Copy, Debug)]
struct SpringCoefficients {
    x_from_x: f64,
    x_from_v: f64,
    v_from_x: f64,
    v_from_v: f64,
}

// Transitions.

/// How a value moves to a new target.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Transition {
    /// It jumps there.
    #[default]
    Instant,
    /// It eases there over a fixed time.
    Timed {
        /// How long the motion takes once it starts.
        duration: Duration,
        /// The curve it follows.
        easing: Easing,
        /// How long the value holds before it starts to move.
        delay: Duration,
    },
    /// A spring pulls it there.
    Spring {
        /// The spring.
        spring: Spring,
        /// How long the value holds before it starts to move.
        delay: Duration,
    },
}

impl Transition {
    /// Eases over `duration` along `easing`.
    pub const fn timed(duration: Duration, easing: Easing) -> Self {
        Self::Timed {
            duration,
            easing,
            delay: Duration::ZERO,
        }
    }

    /// Eases over `millis` milliseconds along [`Easing::STANDARD`].
    pub const fn millis(millis: u64) -> Self {
        Self::timed(Duration::from_millis(millis), Easing::STANDARD)
    }

    /// Follows `spring`.
    pub const fn spring(spring: Spring) -> Self {
        Self::Spring {
            spring,
            delay: Duration::ZERO,
        }
    }

    /// The same transition starting after `delay`. An instant transition stays instant.
    #[must_use]
    pub fn delay(self, delay: Duration) -> Self {
        match self {
            Self::Instant => Self::Instant,
            Self::Timed {
                duration, easing, ..
            } => Self::Timed {
                duration,
                easing,
                delay,
            },
            Self::Spring { spring, .. } => Self::Spring { spring, delay },
        }
    }

    /// Whether the value jumps.
    pub const fn is_instant(&self) -> bool {
        matches!(self, Self::Instant)
    }
}

// Animatable values.

/// The values an [`Animated`] works with internally: they add, subtract and scale.
pub trait Vector:
    Copy + Default + Add<Output = Self> + Sub<Output = Self> + Mul<f32, Output = Self>
{
    /// The largest magnitude among the components.
    fn max_abs(self) -> f32;
}

impl Vector for f32 {
    fn max_abs(self) -> f32 {
        self.abs()
    }
}

/// A vector of `N` numbers, the [`Vector`] of most [`Animatable`] types.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Components<const N: usize>(pub [f32; N]);

impl<const N: usize> Default for Components<N> {
    fn default() -> Self {
        Self([0.0; N])
    }
}

impl<const N: usize> Add for Components<N> {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        let mut out = self.0;
        for (a, b) in out.iter_mut().zip(other.0) {
            *a += b;
        }
        Self(out)
    }
}

impl<const N: usize> Sub for Components<N> {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        let mut out = self.0;
        for (a, b) in out.iter_mut().zip(other.0) {
            *a -= b;
        }
        Self(out)
    }
}

impl<const N: usize> Mul<f32> for Components<N> {
    type Output = Self;

    fn mul(self, factor: f32) -> Self {
        Self(self.0.map(|value| value * factor))
    }
}

impl<const N: usize> Vector for Components<N> {
    fn max_abs(self) -> f32 {
        self.0.iter().fold(0.0, |max, value| max.max(value.abs()))
    }
}

/// A value that can move smoothly between two of its kind.
///
/// It maps to a [`Vector`], which an animation adds, subtracts and scales, and back. Colors map
/// to premultiplied channels, so a fade between a transparent and an opaque color does not pass
/// through a dark fringe.
pub trait Animatable: Copy + PartialEq {
    /// The vector form of the value.
    type Vector: Vector;

    /// How close, in vector units, the value must come to its target to count as there. Each
    /// type picks a step too small to see: a hundredth of a pixel for geometry, about a quarter
    /// of an 8-bit level for colors.
    const TOLERANCE: f32 = 1e-3;

    /// The value as a vector.
    fn to_vector(self) -> Self::Vector;

    /// The value a vector stands for.
    fn from_vector(vector: Self::Vector) -> Self;
}

impl Animatable for f32 {
    type Vector = f32;

    fn to_vector(self) -> f32 {
        self
    }

    fn from_vector(vector: f32) -> Self {
        vector
    }
}

impl Animatable for (f32, f32) {
    type Vector = Components<2>;

    const TOLERANCE: f32 = 0.01;

    fn to_vector(self) -> Components<2> {
        Components([self.0, self.1])
    }

    fn from_vector(vector: Components<2>) -> Self {
        (vector.0[0], vector.0[1])
    }
}

impl Animatable for Bounds {
    type Vector = Components<4>;

    const TOLERANCE: f32 = 0.01;

    fn to_vector(self) -> Components<4> {
        Components([self.x, self.y, self.width, self.height])
    }

    fn from_vector(vector: Components<4>) -> Self {
        let [x, y, width, height] = vector.0;
        Self::new(x, y, width, height)
    }
}

impl Animatable for Corners {
    type Vector = Components<4>;

    const TOLERANCE: f32 = 0.01;

    fn to_vector(self) -> Components<4> {
        Components([
            self.top_left,
            self.top_right,
            self.bottom_right,
            self.bottom_left,
        ])
    }

    fn from_vector(vector: Components<4>) -> Self {
        let [top_left, top_right, bottom_right, bottom_left] = vector.0.map(|r| r.max(0.0));
        Self {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }
}

impl Animatable for Rgba {
    type Vector = Components<4>;

    const TOLERANCE: f32 = 1e-3;

    fn to_vector(self) -> Components<4> {
        let alpha = self.alpha.clamp(0.0, 1.0);
        Components([
            self.red * alpha,
            self.green * alpha,
            self.blue * alpha,
            alpha,
        ])
    }

    fn from_vector(vector: Components<4>) -> Self {
        let [red, green, blue, alpha] = vector.0;
        let alpha = alpha.clamp(0.0, 1.0);
        if alpha <= 0.0 {
            return Self::TRANSPARENT;
        }
        let channel = |value: f32| (value / alpha).clamp(0.0, 1.0);
        Self {
            red: channel(red),
            green: channel(green),
            blue: channel(blue),
            alpha,
        }
    }
}

/// The value between `from` and `to` at `t`, where 0 is `from` and 1 is `to`.
pub fn lerp<T: Animatable>(from: T, to: T, t: f32) -> T {
    let (a, b) = (from.to_vector(), to.to_vector());
    T::from_vector(a + (b - a) * t)
}

// Animated values.

/// How one additive layer of an [`Animated`] value moves back to zero.
#[derive(Clone, Debug, PartialEq)]
enum LayerMotion {
    Timed {
        delay: f64,
        duration: f64,
        easing: Easing,
    },
    Spring {
        delay: f64,
        spring: Spring,
        /// Seconds after the delay until it settles.
        settle: f64,
    },
}

/// One piece of motion: an offset from the target that returns to zero.
#[derive(Clone, Debug, PartialEq)]
struct Layer<V> {
    start: Instant,
    from: V,
    velocity: V,
    /// Whether this layer holds back a target change from [`Animated::animate_to`], rather than
    /// an independent [`Animated::displace`] or [`Animated::impulse`].
    retarget: bool,
    motion: LayerMotion,
}

impl<V: Vector> Layer<V> {
    fn seconds(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.start).as_secs_f64()
    }

    fn delay(&self) -> f64 {
        match &self.motion {
            LayerMotion::Timed { delay, .. } | LayerMotion::Spring { delay, .. } => *delay,
        }
    }

    /// Whether this layer holds back a retarget that has not started moving yet, so a newer
    /// retarget can cancel it and fold its offset into the new jump.
    fn is_pending_retarget(&self, now: Instant) -> bool {
        if !self.retarget || self.velocity.max_abs() != 0.0 {
            return false;
        }
        let elapsed = self.seconds(now);
        elapsed < self.delay() || elapsed == 0.0
    }

    fn end(&self) -> f64 {
        match &self.motion {
            LayerMotion::Timed {
                delay, duration, ..
            } => delay + duration,
            LayerMotion::Spring { delay, settle, .. } => delay + settle,
        }
    }

    fn is_done(&self, now: Instant) -> bool {
        self.seconds(now) >= self.end()
    }

    /// The layer's offset and its velocity per second at `now`.
    fn state(&self, now: Instant) -> (V, V) {
        let elapsed = self.seconds(now);
        match &self.motion {
            LayerMotion::Timed {
                delay,
                duration,
                easing,
            } => {
                if elapsed < *delay {
                    return (self.from, V::default());
                }
                if *duration <= 0.0 || elapsed >= delay + duration {
                    return (V::default(), V::default());
                }
                let progress = narrow((elapsed - delay) / duration);
                let remaining = 1.0 - easing.apply(progress);
                let speed = -easing.slope(progress) / narrow(*duration);
                (self.from * remaining, self.from * speed)
            }
            LayerMotion::Spring {
                delay,
                spring,
                settle,
            } => {
                if elapsed < *delay {
                    return (self.from, V::default());
                }
                let t = elapsed - delay;
                if t >= *settle {
                    return (V::default(), V::default());
                }
                let k = spring.coefficients(t);
                (
                    self.from * narrow(k.x_from_x) + self.velocity * narrow(k.x_from_v),
                    self.from * narrow(k.v_from_x) + self.velocity * narrow(k.v_from_v),
                )
            }
        }
    }
}

/// A value that moves toward a target over time.
///
/// The value is its target plus a stack of additive offsets that each return to zero. Changing
/// the target with a timed [`Transition`] pushes the jump as a new offset, so the value eases
/// from wherever it is, and a change in the middle of a motion blends with it instead of
/// restarting it. A spring folds everything still moving into one spring that starts with the
/// value's current position and velocity. [`Animated::jump_target`] moves the target without
/// animation and leaves the offsets running, so motion in flight carries on around a target
/// that something else, such as a finger, moves directly.
///
/// ```
/// use std::time::{Duration, Instant};
/// use thornyui::anim::{Animated, Transition};
///
/// let start = Instant::now();
/// let mut width = Animated::new(100.0_f32);
/// width.animate_to(200.0, &Transition::millis(300), start);
/// assert_eq!(width.value(start), 100.0);
/// let middle = width.value(start + Duration::from_millis(150));
/// assert!(middle > 100.0 && middle < 200.0);
/// assert_eq!(width.value(start + Duration::from_millis(300)), 200.0);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Animated<T: Animatable> {
    target: T,
    layers: Vec<Layer<T::Vector>>,
}

impl<T: Animatable + Default> Default for Animated<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: Animatable> Animated<T> {
    /// A value at rest at `value`.
    pub const fn new(value: T) -> Self {
        Self {
            target: value,
            layers: Vec::new(),
        }
    }

    /// Where the value is heading.
    pub const fn target(&self) -> T {
        self.target
    }

    /// The value at `now`.
    pub fn value(&self, now: Instant) -> T {
        if self.layers.is_empty() {
            return self.target;
        }
        T::from_vector(self.target.to_vector() + self.offset(now))
    }

    /// How far the value is from its target at `now`, in vector form.
    pub fn offset(&self, now: Instant) -> T::Vector {
        self.layers
            .iter()
            .fold(T::Vector::default(), |sum, layer| sum + layer.state(now).0)
    }

    /// The value's velocity per second at `now`, in vector form.
    pub fn velocity(&self, now: Instant) -> T::Vector {
        self.layers
            .iter()
            .fold(T::Vector::default(), |sum, layer| sum + layer.state(now).1)
    }

    /// Whether the value is still moving at `now`.
    pub fn is_animating(&self, now: Instant) -> bool {
        self.layers.iter().any(|layer| !layer.is_done(now))
    }

    /// When the motion running now ends, if any is.
    pub fn settles_at(&self) -> Option<Instant> {
        self.layers
            .iter()
            .map(|layer| layer.start + Duration::from_secs_f64(layer.end().max(0.0)))
            .max()
    }

    /// Drops the motion that has finished by `now`; returns whether any is left.
    pub fn settle(&mut self, now: Instant) -> bool {
        self.layers.retain(|layer| !layer.is_done(now));
        !self.layers.is_empty()
    }

    /// Stops all motion and puts the value at `value`.
    pub fn snap(&mut self, value: T) {
        self.target = value;
        self.layers.clear();
    }

    /// Moves the target to `target` without animation. Motion already running keeps running
    /// around the new target, so the value follows the target exactly once it settles.
    pub fn jump_target(&mut self, target: T) {
        self.target = target;
    }

    /// Heads for `target` with `transition`, starting from the value and velocity at `now`. A
    /// target equal to the current one changes nothing unless `transition` is
    /// [`Transition::Instant`], so calling this with the same target every frame lets the motion
    /// run to the end.
    pub fn animate_to(&mut self, target: T, transition: &Transition, now: Instant) {
        if transition.is_instant() {
            self.snap(target);
            return;
        }
        if target == self.target {
            return;
        }
        let raw_jump = self.target.to_vector() - target.to_vector();
        if raw_jump.max_abs() < T::TOLERANCE * 0.5 {
            self.target = target;
            return;
        }
        self.settle(now);
        match transition {
            Transition::Instant => self.snap(target),
            Transition::Timed {
                duration,
                easing,
                delay,
            } => {
                let jump = raw_jump + self.cancel_pending_retargets(now);
                self.target = target;
                if jump.max_abs() < T::TOLERANCE * 0.5 {
                    return;
                }
                self.push(Layer {
                    start: now,
                    from: jump,
                    velocity: T::Vector::default(),
                    retarget: true,
                    motion: LayerMotion::Timed {
                        delay: delay.as_secs_f64(),
                        duration: duration.as_secs_f64(),
                        easing: easing.clone(),
                    },
                });
            }
            Transition::Spring { spring, delay } if !delay.is_zero() => {
                let jump = raw_jump + self.cancel_pending_retargets(now);
                self.target = target;
                if jump.max_abs() < T::TOLERANCE * 0.5 {
                    return;
                }
                self.push(spring_layer(
                    now,
                    jump,
                    T::Vector::default(),
                    *spring,
                    *delay,
                    T::TOLERANCE,
                    true,
                ));
            }
            Transition::Spring { spring, .. } => {
                let velocity = self.velocity(now);
                self.retarget_spring(target, *spring, velocity, now);
            }
        }
    }

    /// Drops retarget layers that have not started moving yet and returns their combined offset.
    fn cancel_pending_retargets(&mut self, now: Instant) -> T::Vector {
        let mut cancelled = T::Vector::default();
        self.layers.retain(|layer| {
            if layer.is_pending_retarget(now) {
                cancelled = cancelled + layer.from;
                false
            } else {
                true
            }
        });
        cancelled
    }

    /// Heads for `target` on `spring`, starting from the value at `now` with `velocity`, such as
    /// the speed of a finger that just let go of the value.
    pub fn spring_to(&mut self, target: T, spring: Spring, velocity: T::Vector, now: Instant) {
        self.retarget_spring(target, spring, velocity, now);
    }

    fn retarget_spring(&mut self, target: T, spring: Spring, velocity: T::Vector, now: Instant) {
        let offset = self.offset(now) + self.target.to_vector() - target.to_vector();
        self.target = target;
        self.layers.clear();
        if offset.max_abs() < T::TOLERANCE * 0.5 && velocity.max_abs() < T::TOLERANCE {
            return;
        }
        self.layers.push(spring_layer(
            now,
            offset,
            velocity,
            spring,
            Duration::ZERO,
            T::TOLERANCE,
            true,
        ));
    }

    /// Adds motion on top of the target: the value starts `offset` away from it and returns with
    /// `transition`, while anything already moving keeps moving. A shake or a nudge is a
    /// displacement.
    pub fn displace(&mut self, offset: T::Vector, transition: &Transition, now: Instant) {
        match transition {
            Transition::Instant => {}
            Transition::Timed {
                duration,
                easing,
                delay,
            } => self.push(Layer {
                start: now,
                from: offset,
                velocity: T::Vector::default(),
                retarget: false,
                motion: LayerMotion::Timed {
                    delay: delay.as_secs_f64(),
                    duration: duration.as_secs_f64(),
                    easing: easing.clone(),
                },
            }),
            Transition::Spring { spring, delay } => self.push(spring_layer(
                now,
                offset,
                T::Vector::default(),
                *spring,
                *delay,
                T::TOLERANCE,
                false,
            )),
        }
    }

    /// Kicks the value with `velocity` on `spring`: it swings away from the target and comes
    /// back, on top of anything already moving.
    pub fn impulse(&mut self, velocity: T::Vector, spring: Spring, now: Instant) {
        self.push(spring_layer(
            now,
            T::Vector::default(),
            velocity,
            spring,
            Duration::ZERO,
            T::TOLERANCE,
            false,
        ));
    }

    fn push(&mut self, layer: Layer<T::Vector>) {
        if self.layers.len() >= MAX_LAYERS {
            // Fold the oldest offsets into the new layer's start: the value stays continuous,
            // only the blend of their remaining curves is lost.
            let now = layer.start;
            let fold = self.layers.len() + 1 - MAX_LAYERS;
            let folded = self
                .layers
                .drain(..fold)
                .fold(T::Vector::default(), |sum, old| sum + old.state(now).0);
            let mut layer = layer;
            layer.from = layer.from + folded;
            self.layers.push(layer);
        } else {
            self.layers.push(layer);
        }
    }
}

fn spring_layer<V: Vector>(
    start: Instant,
    from: V,
    velocity: V,
    spring: Spring,
    delay: Duration,
    tolerance: f32,
    retarget: bool,
) -> Layer<V> {
    let settle = spring.settle_seconds(
        f64::from(from.max_abs()),
        f64::from(velocity.max_abs()),
        f64::from(tolerance),
    );
    Layer {
        start,
        from,
        velocity,
        retarget,
        motion: LayerMotion::Spring {
            delay: delay.as_secs_f64(),
            spring,
            settle,
        },
    }
}

// Keyframes.

/// How many times a [`Keyframes`] timeline plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Iterations {
    /// This many times; a fraction ends partway through the last.
    Count(f32),
    /// Forever.
    Infinite,
}

/// Which way each iteration of a [`Keyframes`] timeline plays, as CSS `animation-direction`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Direction {
    /// From the first keyframe to the last every time.
    #[default]
    Normal,
    /// From the last keyframe to the first every time.
    Reverse,
    /// Forward, then backward, and so on.
    Alternate,
    /// Backward, then forward, and so on.
    AlternateReverse,
}

/// One value on a [`Keyframes`] timeline.
#[derive(Clone, Debug, PartialEq)]
struct Keyframe<T> {
    at: f32,
    value: T,
    easing: Option<Easing>,
}

/// A timeline through several values, like a CSS `@keyframes` animation.
///
/// Each keyframe sits at a point from 0 to 1 of an iteration. Between two keyframes the value
/// moves along the easing of the first one, or the timeline's own. Before its delay the timeline
/// shows its first value and once it ends its last, as CSS `animation-fill-mode: both` does.
///
/// ```
/// use std::time::Duration;
/// use thornyui::anim::{Direction, Iterations, Keyframes};
///
/// let pulse = Keyframes::new(Duration::from_millis(400))
///     .at(0.0, 1.0_f32)
///     .at(0.5, 0.4)
///     .at(1.0, 1.0)
///     .iterations(Iterations::Infinite)
///     .direction(Direction::Alternate);
/// assert!((pulse.sample(Duration::from_millis(200)) - 0.4).abs() < 1e-6);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Keyframes<T: Animatable> {
    frames: Vec<Keyframe<T>>,
    duration: Duration,
    delay: Duration,
    easing: Easing,
    iterations: Iterations,
    direction: Direction,
}

impl<T: Animatable> Keyframes<T> {
    /// An empty timeline whose iterations last `duration`.
    pub fn new(duration: Duration) -> Self {
        Self {
            frames: Vec::new(),
            duration,
            delay: Duration::ZERO,
            easing: Easing::Identity,
            iterations: Iterations::Count(1.0),
            direction: Direction::Normal,
        }
    }

    /// Adds `value` at `at`, from 0 to 1 of an iteration. Keyframes keep their order by `at`;
    /// a keyframe at the same point as another goes after it.
    #[must_use]
    pub fn at(self, at: f32, value: T) -> Self {
        self.insert(at, value, None)
    }

    /// Adds `value` at `at` and moves on to the next keyframe along `easing`.
    #[must_use]
    pub fn at_eased(self, at: f32, value: T, easing: Easing) -> Self {
        self.insert(at, value, Some(easing))
    }

    fn insert(mut self, at: f32, value: T, easing: Option<Easing>) -> Self {
        let at = if at.is_finite() {
            at.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let index = self.frames.partition_point(|frame| frame.at <= at);
        self.frames.insert(index, Keyframe { at, value, easing });
        self
    }

    /// The easing between keyframes that name none; [`Easing::Identity`] unless set.
    #[must_use]
    pub fn easing(mut self, easing: Easing) -> Self {
        self.easing = easing;
        self
    }

    /// How long the timeline waits before it starts.
    #[must_use]
    pub const fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// How many times it plays; once unless set. Counts that are not finite and positive play
    /// once.
    #[must_use]
    pub const fn iterations(mut self, iterations: Iterations) -> Self {
        self.iterations = match iterations {
            Iterations::Count(count) if !(count.is_finite() && count > 0.0) => {
                Iterations::Count(1.0)
            }
            other => other,
        };
        self
    }

    /// Which way each iteration plays.
    #[must_use]
    pub const fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// How long one iteration lasts.
    pub const fn duration(&self) -> Duration {
        self.duration
    }

    /// How long the whole timeline lasts with its delay, or `None` when it plays forever.
    pub fn total_duration(&self) -> Option<Duration> {
        match self.iterations {
            Iterations::Infinite => None,
            Iterations::Count(count) => Some(self.delay + self.duration.mul_f64(f64::from(count))),
        }
    }

    /// Whether the timeline has ended `elapsed` after it started.
    pub fn is_finished(&self, elapsed: Duration) -> bool {
        self.total_duration().is_some_and(|total| elapsed >= total)
    }

    /// The value `elapsed` after the timeline started, or `None` when it has no keyframes.
    pub fn try_sample(&self, elapsed: Duration) -> Option<T> {
        let (iteration, progress) = self.position(elapsed);
        let reversed = match self.direction {
            Direction::Normal => false,
            Direction::Reverse => true,
            Direction::Alternate => iteration % 2 == 1,
            Direction::AlternateReverse => iteration % 2 == 0,
        };
        self.try_sample_progress(if reversed { 1.0 - progress } else { progress })
    }

    /// [`Keyframes::try_sample`] for a timeline that has keyframes.
    ///
    /// # Panics
    ///
    /// Panics if the timeline has no keyframes.
    pub fn sample(&self, elapsed: Duration) -> T {
        self.try_sample(elapsed)
            .expect("a timeline is sampled only once it has keyframes")
    }

    /// The value at `progress`, from 0 to 1, through a single forward iteration, ignoring the
    /// delay, iterations and direction; for timelines driven by something other than time, such
    /// as a scroll position. `None` when the timeline has no keyframes.
    pub fn try_sample_progress(&self, progress: f32) -> Option<T> {
        let progress = if progress.is_nan() {
            0.0
        } else {
            progress.clamp(0.0, 1.0)
        };
        let first = self.frames.first()?;
        if progress <= first.at {
            return Some(first.value);
        }
        for pair in self.frames.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if progress <= b.at {
                let span = b.at - a.at;
                if span <= f32::EPSILON {
                    return Some(b.value);
                }
                let local = (progress - a.at) / span;
                let eased = a.easing.as_ref().unwrap_or(&self.easing).apply(local);
                return Some(lerp(a.value, b.value, eased));
            }
        }
        self.frames.last().map(|last| last.value)
    }

    /// The iteration and the progress through it `elapsed` after the start, with the fill
    /// before the delay and after the end.
    fn position(&self, elapsed: Duration) -> (u64, f32) {
        let Some(active) = elapsed.checked_sub(self.delay) else {
            return (0, 0.0);
        };
        let duration = self.duration.as_secs_f64();
        if duration <= 0.0 {
            return self.end_position();
        }
        let cycles = active.as_secs_f64() / duration;
        if let Iterations::Count(count) = self.iterations
            && cycles >= f64::from(count)
        {
            return self.end_position();
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "elapsed time is not negative and iterations stay far below u64::MAX"
        )]
        let iteration = cycles.floor() as u64;
        (iteration, narrow(cycles.fract()))
    }

    /// Where a finished timeline rests: the end of its last iteration, or partway through it
    /// for a fractional count.
    fn end_position(&self) -> (u64, f32) {
        match self.iterations {
            Iterations::Infinite => (0, 1.0),
            Iterations::Count(count) => {
                let count = f64::from(count);
                let fraction = count.fract();
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "iteration counts are positive and small"
                )]
                if fraction == 0.0 {
                    ((count as u64).saturating_sub(1), 1.0)
                } else {
                    (count.floor() as u64, narrow(fraction))
                }
            }
        }
    }
}

/// The share of the way `value` has come from `start` to `end`, clamped to `0..=1`; for driving
/// a [`Keyframes`] timeline or an [`Easing`] from a scroll position or a drag.
pub fn progress(value: f32, start: f32, end: f32) -> f32 {
    let span = end - start;
    if span.abs() <= f32::EPSILON || !value.is_finite() {
        return if value >= end { 1.0 } else { 0.0 };
    }
    ((value - start) / span).clamp(0.0, 1.0)
}

/// Snaps a logical offset to whole physical pixels at `scale`, so content moved by it lands on
/// the same pixel grid as at rest and draws the same pixels, only shifted.
pub fn snap_to_pixels(offset: f32, scale: f32) -> f32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (offset * scale).round() / scale
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, tolerance: f32) -> bool {
        (a - b).abs() <= tolerance
    }

    #[test]
    fn bezier_curves_match_css_reference_points() {
        // Values from browsers' cubic-bezier evaluation.
        let ease = Easing::EASE;
        assert!(
            close(ease.apply(0.25), 0.409_4, 2e-3),
            "{}",
            ease.apply(0.25)
        );
        assert!(close(ease.apply(0.5), 0.802_4, 2e-3), "{}", ease.apply(0.5));
        assert!(
            close(ease.apply(0.75), 0.960_4, 2e-3),
            "{}",
            ease.apply(0.75)
        );
        let in_out = Easing::EASE_IN_OUT;
        assert!(close(in_out.apply(0.5), 0.5, 1e-5));
        for easing in [
            Easing::EASE,
            Easing::EASE_IN,
            Easing::EASE_OUT,
            Easing::STANDARD,
        ] {
            assert_eq!(easing.apply(0.0), 0.0);
            assert!(close(easing.apply(1.0), 1.0, 1e-6));
        }
        let overshoot = Easing::cubic_bezier(0.3, 1.6, 0.6, 1.0);
        let peak = (1..100_u8)
            .map(|i| overshoot.apply(f32::from(i) / 100.0))
            .fold(0.0, f32::max);
        assert!(peak > 1.05, "the curve overshoots: {peak}");
    }

    #[test]
    fn steps_follow_css() {
        let end = Easing::steps(4, StepPosition::JumpEnd);
        assert_eq!(end.apply(0.0), 0.0);
        assert_eq!(end.apply(0.24), 0.0);
        assert_eq!(end.apply(0.25), 0.25);
        assert_eq!(end.apply(0.99), 0.75);
        assert_eq!(end.apply(1.0), 1.0);
        let start = Easing::steps(4, StepPosition::JumpStart);
        assert_eq!(start.apply(0.0), 0.25);
        assert_eq!(start.apply(0.8), 1.0);
        let none = Easing::steps(5, StepPosition::JumpNone);
        assert_eq!(none.apply(0.0), 0.0);
        assert_eq!(none.apply(0.2), 0.25);
        assert_eq!(none.apply(1.0), 1.0);
        let both = Easing::steps(3, StepPosition::JumpBoth);
        assert_eq!(both.apply(0.0), 0.25);
        assert_eq!(both.apply(0.5), 0.5);
        assert_eq!(both.apply(1.0), 1.0);
    }

    #[test]
    fn linear_stops_interpolate_and_hold() {
        let easing = Easing::linear([(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)]);
        assert_eq!(easing.apply(0.25), 0.4);
        assert!(close(easing.apply(0.75), 0.9, 1e-6));
        let held = Easing::linear([(0.2, 0.0), (0.4, 1.0)]);
        assert_eq!(held.apply(0.1), 0.0);
        assert_eq!(held.apply(0.9), 1.0);
        // Out-of-order inputs clamp to the one before.
        let clamped = Easing::linear([(0.5, 0.0), (0.2, 1.0)]);
        assert_eq!(clamped.apply(0.6), 1.0);
        assert_eq!(Easing::linear([]), Easing::Identity);
    }

    #[test]
    fn curve_families_start_at_zero_end_at_one_and_mirror() {
        use Curve::*;
        for curve in [
            Sine, Quad, Cubic, Quart, Quint, Expo, Circ, Back, Elastic, Bounce,
        ] {
            for easing in [Easing::In(curve), Easing::Out(curve), Easing::InOut(curve)] {
                assert!(close(easing.apply(0.0), 0.0, 1e-3), "{easing:?} at 0");
                assert!(close(easing.apply(1.0), 1.0, 1e-3), "{easing:?} at 1");
            }
            for i in 0..=10_u8 {
                let x = f32::from(i) / 10.0;
                let sum = Easing::In(curve).apply(x) + Easing::Out(curve).apply(1.0 - x);
                assert!(close(sum, 1.0, 1e-5), "{curve:?} in and out mirror at {x}");
            }
            assert!(
                close(Easing::InOut(curve).apply(0.5), 0.5, 1e-5),
                "{curve:?}"
            );
        }
        assert!(Easing::In(Back).apply(0.2) < 0.0, "back pulls back first");
        assert!(Easing::Out(Elastic).apply(0.2) > 1.0, "elastic overshoots");
        assert!(
            close(Easing::Out(Bounce).apply(1.0 / 2.75), 1.0, 1e-5),
            "first landing"
        );
    }

    #[test]
    fn springs_solve_the_differential_equation() {
        for spring in [
            Spring::SMOOTH,
            Spring::BOUNCY,
            Spring::new(170.0, 40.0, 1.0),
            Spring::new(100.0, 60.0, 2.0),
        ] {
            let (stiffness, damping, mass) = (spring.stiffness, spring.damping, spring.mass);
            let (x0, v0) = (40.0, -300.0);
            let (x, v) = spring.state(x0, v0, 0.0);
            assert!(
                close(x, x0, 1e-3) && close(v, v0, 1e-2),
                "{spring:?} starts at rest point"
            );
            // Check m x'' + c x' + k x = 0 with finite differences.
            for t in [0.05_f32, 0.2, 0.6] {
                let h = 1e-3;
                let (_, v_before) = spring.state(x0, v0, t - h);
                let (x_now, v_now) = spring.state(x0, v0, t);
                let (_, v_after) = spring.state(x0, v0, t + h);
                let acceleration = (v_after - v_before) / (2.0 * h);
                let residual = mass * acceleration + damping * v_now + stiffness * x_now;
                assert!(
                    residual.abs() < 0.5,
                    "{spring:?} at {t}: residual {residual}"
                );
                let (x_after, _) = spring.state(x0, v0, t + h);
                let (x_before, _) = spring.state(x0, v0, t - h);
                assert!(
                    close((x_after - x_before) / (2.0 * h), v_now, 0.05),
                    "velocity"
                );
            }
        }
    }

    #[test]
    fn springs_settle_within_their_settle_time() {
        for spring in [
            Spring::SMOOTH,
            Spring::BOUNCY,
            Spring::SNAPPY,
            Spring::new(100.0, 60.0, 2.0),
        ] {
            let settle = spring.settle_time(100.0, 500.0, 0.01);
            assert!(settle > 0.0 && settle < 10.0, "{spring:?}: {settle}");
            let mut t = settle;
            while t < settle + 2.0 {
                let (x, _) = spring.state(100.0, 500.0, t);
                assert!(x.abs() <= 0.01, "{spring:?} stays settled at {t}: {x}");
                t += 0.01;
            }
        }
        assert_eq!(Spring::SMOOTH.settle_time(0.0, 0.0, 0.01), 0.0);
        let free = Spring::new(100.0, 0.0, 1.0);
        assert_eq!(
            free.settle_time(1.0, 0.0, 0.01),
            60.0,
            "an undamped spring is capped"
        );
        assert!(close(
            Spring::from_response(0.4, 1.0).damping_ratio(),
            1.0,
            1e-5
        ));
    }

    #[test]
    fn timed_retargets_blend_without_jumps() {
        let start = Instant::now();
        let mut value = Animated::new(0.0_f32);
        value.animate_to(100.0, &Transition::millis(200), start);
        let mid = start + Duration::from_millis(100);
        let before = value.value(mid);
        value.animate_to(-50.0, &Transition::millis(200), mid);
        assert!(close(value.value(mid), before, 1e-4), "no jump on retarget");
        assert!(value.is_animating(mid));
        let end = mid + Duration::from_millis(200);
        assert_eq!(value.value(end), -50.0);
        assert!(!value.is_animating(end));
        assert!(!value.settle(end));
    }

    #[test]
    fn spring_retargets_keep_velocity() {
        let start = Instant::now();
        let mut value = Animated::new(0.0_f32);
        let spring = Transition::spring(Spring::SMOOTH);
        value.animate_to(100.0, &spring, start);
        let mid = start + Duration::from_millis(80);
        let (position, velocity) = (value.value(mid), value.velocity(mid));
        assert!(velocity > 0.0);
        value.animate_to(300.0, &spring, mid);
        assert!(
            close(value.value(mid), position, 1e-3),
            "continuous position"
        );
        assert!(
            close(value.velocity(mid), velocity, 0.5),
            "continuous velocity"
        );
        let settle = value.settles_at().expect("moving");
        assert!(close(value.value(settle), 300.0, 0.01));
    }

    #[test]
    fn jump_target_keeps_motion_in_flight() {
        let start = Instant::now();
        let mut value = Animated::new(Bounds::new(0.0, 0.0, 100.0, 50.0));
        value.animate_to(
            Bounds::new(0.0, 0.0, 200.0, 50.0),
            &Transition::millis(300),
            start,
        );
        let mid = start + Duration::from_millis(150);
        let width = value.value(mid).width;
        // A finger drags the box while it grows.
        value.jump_target(Bounds::new(40.0, 10.0, 200.0, 50.0));
        let moved = value.value(mid);
        assert_eq!(
            (moved.x, moved.y),
            (40.0, 10.0),
            "follows the finger exactly"
        );
        assert!(close(moved.width, width, 1e-4), "still growing");
        let end = start + Duration::from_millis(300);
        assert_eq!(value.value(end), Bounds::new(40.0, 10.0, 200.0, 50.0));
    }

    #[test]
    fn equal_targets_do_not_restart_and_tiny_ones_snap() {
        let start = Instant::now();
        let mut value = Animated::new(0.0_f32);
        value.animate_to(10.0, &Transition::millis(100), start);
        let later = start + Duration::from_millis(50);
        let before = value.value(later);
        value.animate_to(10.0, &Transition::millis(100), later);
        assert_eq!(value.value(later), before);
        let mut still = Animated::new(5.0_f32);
        still.animate_to(5.000_1, &Transition::millis(100), start);
        assert!(!still.is_animating(start));
    }

    #[test]
    fn displacements_impulses_and_delays_add_up() {
        let start = Instant::now();
        let mut value = Animated::new((0.0_f32, 0.0_f32));
        value.displace(Components([10.0, 0.0]), &Transition::millis(100), start);
        assert_eq!(value.value(start), (10.0, 0.0));
        value.impulse(Components([0.0, 200.0]), Spring::BOUNCY, start);
        let soon = start + Duration::from_millis(50);
        assert!(value.value(soon).1 > 0.0, "the kick moves it");
        let done = value.settles_at().expect("moving");
        let rest = value.value(done);
        assert!(rest.0.abs() < 0.01 && rest.1.abs() < 0.01, "{rest:?}");

        let mut delayed = Animated::new(0.0_f32);
        let transition = Transition::millis(100).delay(Duration::from_millis(50));
        delayed.animate_to(1.0, &transition, start);
        assert_eq!(
            delayed.value(start + Duration::from_millis(40)),
            0.0,
            "holds"
        );
        assert_eq!(delayed.value(start + Duration::from_millis(150)), 1.0);
    }

    #[test]
    fn interrupting_a_delayed_retarget_cancels_the_unstarted_layer() {
        let start = Instant::now();
        let ms = Duration::from_millis;

        // Reversing back to the starting value before a delayed timed transition starts leaves
        // no stale layer and never overshoots.
        let mut timed = Animated::new(0.0_f32);
        timed.animate_to(100.0, &Transition::millis(160).delay(ms(420)), start);
        timed.animate_to(0.0, &Transition::millis(140), start + ms(100));
        assert!(!timed.is_animating(start + ms(100)));
        assert_eq!(timed.settles_at(), None);
        for offset in [100, 170, 240, 420, 500, 600] {
            assert_eq!(timed.value(start + ms(offset)), 0.0, "at {offset} ms");
        }

        // Same when reversing a delayed spring with a timed fade (as on an exiting taskbar pill).
        let mut spring = Animated::new(0.0_f32);
        spring.animate_to(
            16.0,
            &Transition::spring(Spring::SNAPPY).delay(ms(420)),
            start,
        );
        spring.animate_to(0.0, &Transition::millis(140), start + ms(100));
        assert!(!spring.is_animating(start + ms(100)));
        assert_eq!(spring.settles_at(), None);
        assert_eq!(spring.value(start + ms(450)), 0.0);

        // Retargeting to a third value while delayed moves straight there without going backwards.
        let mut redirected = Animated::new(0.0_f32);
        redirected.animate_to(100.0, &Transition::millis(100).delay(ms(500)), start);
        redirected.animate_to(50.0, &Transition::millis(100), start + ms(100));
        for offset in (100..=600).step_by(20) {
            let v = redirected.value(start + ms(offset));
            assert!(
                (0.0..=50.0).contains(&v),
                "stays between 0 and 50 at {offset} ms: {v}"
            );
        }
        assert!(!redirected.is_animating(start + ms(200)));
        assert_eq!(redirected.value(start + ms(200)), 50.0);

        // An in-flight layer stays continuous when a later delayed retarget on top of it is
        // cancelled.
        let mut layered = Animated::new(0.0_f32);
        layered.animate_to(50.0, &Transition::millis(200), start);
        let at_50 = layered.value(start + ms(50));
        layered.animate_to(
            100.0,
            &Transition::millis(200).delay(ms(300)),
            start + ms(50),
        );
        assert!(close(layered.value(start + ms(50)), at_50, 1e-4));
        let at_100 = layered.value(start + ms(100));
        layered.animate_to(50.0, &Transition::millis(200), start + ms(100));
        assert!(close(layered.value(start + ms(100)), at_100, 1e-4));
        assert!(!layered.is_animating(start + ms(200)));
        assert_eq!(layered.value(start + ms(200)), 50.0);

        // Same-instant retargeting replaces the unstarted target cleanly.
        let mut instant_flip = Animated::new(0.0_f32);
        instant_flip.animate_to(100.0, &Transition::millis(300), start);
        instant_flip.animate_to(0.0, &Transition::millis(100), start);
        assert!(!instant_flip.is_animating(start));
        assert_eq!(instant_flip.value(start + ms(100)), 0.0);

        // A delayed displacement is independent and survives a retarget.
        let mut displaced = Animated::new(0.0_f32);
        displaced.displace(10.0, &Transition::millis(100).delay(ms(200)), start);
        displaced.animate_to(50.0, &Transition::millis(100), start + ms(50));
        assert!(close(displaced.value(start + ms(50)), 10.0, 1e-4));
        assert!(close(displaced.value(start + ms(150)), 60.0, 1e-4));
        assert!(close(displaced.value(start + ms(300)), 50.0, 1e-4));
    }

    #[test]
    fn instant_transition_snaps_even_when_target_is_unchanged() {
        let start = Instant::now();
        let mut value = Animated::new(0.0_f32);
        value.animate_to(1.0, &Transition::millis(200), start);
        let mid = start + Duration::from_millis(50);
        assert!(value.value(mid) < 0.9);
        value.animate_to(1.0, &Transition::Instant, mid);
        assert_eq!(value.value(mid), 1.0);
        assert!(!value.is_animating(mid));
    }

    #[test]
    fn layers_fold_without_jumps() {
        let start = Instant::now();
        let mut value = Animated::new(0.0_f32);
        let mut now = start;
        for step in 0..40_u8 {
            let before = value.value(now);
            value.animate_to(f32::from(step) * 3.0, &Transition::millis(500), now);
            assert!(close(value.value(now), before, 1e-3), "step {step}");
            now += Duration::from_millis(8);
        }
        assert!(value.layers.len() <= MAX_LAYERS);
    }

    #[test]
    fn colors_fade_premultiplied() {
        let clear = Rgba::TRANSPARENT;
        let white = Rgba {
            red: 1.0,
            green: 1.0,
            blue: 1.0,
            alpha: 1.0,
        };
        let half = lerp(clear, white, 0.5);
        assert_eq!(half.red, 1.0, "no dark fringe: {half:?}");
        assert!(close(half.alpha, 0.5, 1e-6));
    }

    #[test]
    fn keyframes_iterate_alternate_and_fill() {
        let frames = Keyframes::new(Duration::from_millis(100))
            .at(0.0, 0.0_f32)
            .at(1.0, 10.0)
            .delay(Duration::from_millis(20))
            .iterations(Iterations::Count(2.5))
            .direction(Direction::Alternate);
        assert_eq!(frames.sample(Duration::ZERO), 0.0, "fills backwards");
        assert!(close(frames.sample(Duration::from_millis(70)), 5.0, 1e-4));
        assert!(
            close(frames.sample(Duration::from_millis(145)), 7.5, 1e-4),
            "second runs back"
        );
        assert_eq!(frames.total_duration(), Some(Duration::from_millis(270)));
        assert!(frames.is_finished(Duration::from_millis(270)));
        assert!(
            close(frames.sample(Duration::from_millis(400)), 5.0, 1e-4),
            "rests mid-third"
        );
        let eased = Keyframes::new(Duration::from_secs(1))
            .at_eased(0.0, 0.0_f32, Easing::steps(2, StepPosition::JumpEnd))
            .at(1.0, 1.0);
        assert_eq!(eased.sample_progress_or(0.3), 0.0);
        assert_eq!(eased.sample_progress_or(0.6), 0.5);
        assert_eq!(
            Keyframes::<f32>::new(Duration::from_secs(1)).try_sample(Duration::ZERO),
            None
        );
    }

    impl Keyframes<f32> {
        fn sample_progress_or(&self, progress: f32) -> f32 {
            self.try_sample_progress(progress).unwrap_or(f32::NAN)
        }
    }

    #[test]
    fn progress_and_pixel_snapping() {
        assert_eq!(progress(5.0, 0.0, 10.0), 0.5);
        assert_eq!(progress(-1.0, 0.0, 10.0), 0.0);
        assert_eq!(progress(20.0, 10.0, 0.0), 0.0);
        assert_eq!(progress(3.0, 3.0, 3.0), 1.0);
        assert_eq!(snap_to_pixels(1.3, 1.0), 1.0);
        assert_eq!(snap_to_pixels(1.3, 2.0), 1.5);
        assert_eq!(snap_to_pixels(1.3, f32::NAN), 1.0);
    }
}
