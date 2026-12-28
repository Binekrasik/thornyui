//! [`Slider`], a thick track after Material 3 Expressive's with a handle to take hold of.
//!
//! The fill is a tint that lets the panel through, and only the handle is solid. A gap on both
//! sides sets the handle apart from the track, except at the track's ends, which it reaches. It is
//! as tall as the track at rest. While held it grows past the track and gets slimmer around its
//! centre, and nothing else moves.
//!
//! The track is as tall as a compact button and presses count a little above and below it, so rows
//! of sliders fit a finger without looking oversized on a desktop.
use super::{HOVER_FADE, faded};
use crate::{
    event::{Event, Key, PointerButton},
    ui::{Axis, EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use std::{cell::Cell, ops::RangeInclusive, rc::Rc};
use thornyui::{
    Bounds, Quad, Rgba, Scene, Theme,
    anim::{Spring, Transition},
    controls::{Levels, lit_fill},
    geometry::coordinate,
    scene::Corners,
};

/// How far a slider reaches above and below its track, in logical pixels. Presses count there too,
/// and a held handle grows into it. Panels that line other controls up with the track need it.
pub const SLIDER_REACH: u32 = 6;
/// [`SLIDER_REACH`] of a compact slider.
const COMPACT_REACH: u32 = 4;
/// The width a slider takes where nothing stretches it.
const WIDTH: f32 = 200.0;
/// Corner radius of the track.
const RADIUS: f32 = 6.0;
/// Corner radius of the two ends facing the handle.
const INNER_RADIUS: f32 = 3.0;
const HANDLE_WIDTH: f32 = 8.0;
/// How much a held handle draws in on either side, which its gaps gain.
const HELD_SQUEEZE: f32 = 1.0;
/// Space on each side of the handle at rest.
const HANDLE_GAP: f32 = 4.0;
/// The width below which a part of the track beside the handle fades out.
const FADE_WIDTH: f32 = 6.0;
/// How far a held handle reaches above and below the track.
const HELD_GROWTH: f32 = 4.0;
/// How far beside the handle a press still takes hold of it.
const HANDLE_SLOP: f32 = 6.0;
/// Width of the mark at the previous value.
const MARK_WIDTH: f32 = 4.0;
/// Height of the mark as a share of the track.
const MARK_HEIGHT: f32 = 0.45;
/// Opacity of the mark, in the text's color, which makes it a grey a little apart from the track.
const MARK_ALPHA: f32 = 0.35;
/// The distance from the handle over which the mark fades in.
const MARK_FADE: f32 = 4.0;
/// Opacity of the fill, which the panel shows through.
const FILL_ALPHA: f32 = 0.6;
/// Opacity of the fill of a muted slider.
const MUTED_FILL_ALPHA: f32 = 0.3;
/// How much of its opacity everything on a disabled slider keeps.
const DISABLED_ALPHA: f32 = 0.4;
/// Steps farther apart than this on the track are places of their own: a held handle moves from one
/// to the next instead of following the pointer between them.
const FAR_STEP: f32 = 8.0;

/// How the handle travels to a value set by a click, a key or another program. Material's fast
/// spatial spring with the overshoot damped, which would show as a wrong value.
const TRAVEL: Transition = Transition::spring(Spring::from_response(0.22, 0.9));
/// How the handle changes shape: Material Expressive's fast spatial spring, overshoot included.
const RESHAPE: Transition = Transition::spring(Spring::from_response(0.22, 0.6));

/// A press on the slider, kept across rebuilds while it lasts, and where the handle was drawn.
#[derive(Default)]
struct Hold {
    /// Where the pointer has the handle, from 0 to 1, between the values it sets.
    fraction: Option<f32>,
    /// How far right of the handle's centre the pointer took hold of it.
    offset: f32,
    /// Whether the pointer moved since the press. From then on the handle follows it exactly.
    moved: bool,
    /// Where the handle was last drawn, from 0 to 1, once there was a press.
    drawn: Cell<Option<f32>>,
    /// How far the handle was behind the pointer when it first moved, for painting to catch up on.
    lag: Cell<Option<f32>>,
}

/// A horizontal slider that picks a number in a range by dragging, clicking or the keyboard.
///
/// Pressing the handle, or a little beside it, takes hold of it without changing the value; a press
/// elsewhere brings it there. The arrow keys move one step, Page Up and Page Down about a tenth of
/// the range, and Home and End go to its ends. Under the pointer or keyboard focus the fill and the
/// handle brighten.
pub struct Slider<M> {
    value: f32,
    range: RangeInclusive<f32>,
    step: f32,
    previous: Option<f32>,
    muted: bool,
    compact: bool,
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
        previous: None,
        muted: false,
        compact: false,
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

    /// Marks the value to find the way back to, such as the one from before the slider's view
    /// opened. The handle hides the mark while it is there. Values that are not finite have none.
    #[must_use]
    pub fn previous(mut self, value: Option<f32>) -> Self {
        self.previous = value.filter(|value| value.is_finite());
        self
    }

    /// Draws the slider in grey while its value has no effect, such as the volume of a muted
    /// device. It still takes input.
    #[must_use]
    pub const fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Makes the slider shorter, for dense panels: as tall as a compact button with the space
    /// above and below its track.
    #[must_use]
    pub const fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// How far the slider reaches above and below its track.
    const fn reach(&self) -> u32 {
        if self.compact {
            COMPACT_REACH
        } else {
            SLIDER_REACH
        }
    }

    /// The value `fraction` of the way along the range, snapped to the step.
    fn value_at(&self, fraction: f32) -> f32 {
        let (start, end) = (*self.range.start(), *self.range.end());
        let raw = start + (end - start) * fraction.clamp(0.0, 1.0);
        let snapped = start + ((raw - start) / self.step).round() * self.step;
        snapped.clamp(start, end)
    }

    /// How far along the range `value` is, from 0 to 1.
    fn fraction_of(&self, value: f32) -> f32 {
        let (start, end) = (*self.range.start(), *self.range.end());
        ((value - start) / (end - start)).clamp(0.0, 1.0)
    }

    /// Whether the steps are so far apart in a slider at `bounds` that the handle stops at each.
    fn steps_apart(&self, bounds: Bounds) -> bool {
        self.fraction_of(self.range.start() + self.step) * travel(bounds) > FAR_STEP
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
        }
        cx.request_paint();
    }
}

/// How far the handle's centre can travel in a slider at `bounds`.
fn travel(bounds: Bounds) -> f32 {
    (bounds.width - HANDLE_WIDTH).max(1.0)
}

/// The centre of the handle `fraction` of the way along a slider at `bounds`.
fn handle_centre(bounds: Bounds, fraction: f32, rtl: bool) -> f32 {
    let along = if rtl { 1.0 - fraction } else { fraction };
    bounds.x + HANDLE_WIDTH / 2.0 + along * travel(bounds)
}

/// The inverse of [`handle_centre`], limited to the track.
fn fraction_at(bounds: Bounds, centre: f32, rtl: bool) -> f32 {
    let along = ((centre - bounds.x - HANDLE_WIDTH / 2.0) / travel(bounds)).clamp(0.0, 1.0);
    if rtl { 1.0 - along } else { along }
}

/// `length` rounded to whole physical pixels at `scale`, but at least one.
fn whole_pixels(length: f32, scale: f32) -> f32 {
    (length * scale).round().max(1.0) / scale
}

/// One frame of the slider, in the coordinates of its surface.
struct Drawing {
    track: Bounds,
    /// The left edge the handle has at rest.
    handle: f32,
    /// The centre of the mark at the previous value.
    mark: Option<f32>,
    /// How far the handle is into its held shape. A spring takes it a little past 0 and 1.
    held: f32,
    /// The color of the handle and the fill.
    color: Rgba,
    enabled: bool,
    /// Opacity of the fill.
    fill_alpha: f32,
    rtl: bool,
}

impl Drawing {
    fn paint(&self, scene: &mut Scene, theme: &Theme) {
        let scale = scene.scale();
        // The track makes room for the resting handle, so it stays still when that is held.
        let resting = Bounds::new(
            self.handle,
            self.track.y,
            whole_pixels(HANDLE_WIDTH, scale),
            self.track.height,
        );
        let gap = whole_pixels(HANDLE_GAP, scale);
        let left = Bounds::new(
            self.track.x,
            self.track.y,
            resting.x - gap - self.track.x,
            self.track.height,
        );
        let right = Bounds::new(
            resting.right() + gap,
            self.track.y,
            self.track.right() - resting.right() - gap,
            self.track.height,
        );
        let mut fill = self.color;
        if !theme.high_contrast {
            fill.alpha *= self.fill_alpha;
        }
        let empty = if self.enabled {
            theme.control_fill
        } else {
            faded(theme.control_fill, DISABLED_ALPHA)
        };
        let (left_fill, right_fill) = if self.rtl {
            (empty, fill)
        } else {
            (fill, empty)
        };

        // What is left of the track beside a handle close to its end fades out, or it would end up
        // as a hard line.
        let fitted = |color: Rgba, part: Bounds| faded(color, part.width / FADE_WIDTH);

        // The clip rounds the outer corners, also of a part narrower than its corner.
        scene.push_rounded_clip(self.track, RADIUS);
        if left.width > 0.0 {
            scene.quad(
                Quad::filled(left, fitted(left_fill, left)).corners(Corners {
                    top_right: INNER_RADIUS,
                    bottom_right: INNER_RADIUS,
                    ..Corners::default()
                }),
            );
        }
        if right.width > 0.0 {
            scene.quad(
                Quad::filled(right, fitted(right_fill, right)).corners(Corners {
                    top_left: INNER_RADIUS,
                    bottom_left: INNER_RADIUS,
                    ..Corners::default()
                }),
            );
        }
        scene.pop_clip();
        self.paint_mark(scene, theme, resting, gap);
        let growth = (HELD_GROWTH * self.held).max(0.0);
        let handle = resting.inset(whole_pixels(HELD_SQUEEZE, scale) * self.held, -growth);
        scene.quad(Quad::filled(handle, self.color).rounded(handle.width / 2.0));
    }

    /// Marks the previous value, unless the handle or its gap is there.
    fn paint_mark(&self, scene: &mut Scene, theme: &Theme, handle: Bounds, gap: f32) {
        let Some(centre) = self.mark else {
            return;
        };
        let handle_centre = handle.x + handle.width / 2.0;
        let clear = (centre - handle_centre).abs() - f32::midpoint(handle.width, MARK_WIDTH) - gap;
        let shown = (clear / MARK_FADE).clamp(0.0, 1.0);
        if shown <= 0.0 {
            return;
        }
        let on_fill = (centre < handle_centre) != self.rtl;
        let mut color = if theme.high_contrast && on_fill {
            // The opaque fill stands out from the panel, so the panel's color does from the fill.
            theme.menu_fill
        } else {
            theme.text_primary
        };
        color.alpha = if theme.high_contrast {
            shown
        } else {
            color.alpha * MARK_ALPHA * shown
        };
        if !self.enabled {
            color = faded(color, DISABLED_ALPHA);
        }
        let height = self.track.height * MARK_HEIGHT;
        let mark = Bounds::new(
            centre - MARK_WIDTH / 2.0,
            self.track.y + (self.track.height - height) / 2.0,
            MARK_WIDTH,
            height,
        )
        .snapped(scene.scale());
        scene.quad(Quad::filled(mark, color).rounded(mark.width / 2.0));
    }
}

impl<M: 'static> Widget<M> for Slider<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let theme = cx.theme();
        let height = if self.compact {
            theme.compact_control_height()
        } else {
            theme.compact_control_height() + 2 * SLIDER_REACH
        };
        let narrowest = 2.0 * HANDLE_WIDTH;
        Size::new(
            WIDTH.clamp(narrowest, available.width.max(narrowest)),
            coordinate(height),
        )
    }

    fn flex(&self, axis: Axis) -> f32 {
        if axis == Axis::Horizontal { 1.0 } else { 0.0 }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let bounds = cx.bounds();
        let hold = cx.state::<Hold>();
        let enabled = self.on_change.is_some();
        let pointer = hold.and_then(|hold| hold.fraction).filter(|_| enabled);
        let follows = pointer.filter(|_| !self.steps_apart(bounds));
        let target = follows.unwrap_or_else(|| self.fraction_of(self.value));
        let motion = if follows.is_some() && hold.is_some_and(|hold| hold.moved) {
            Transition::Instant
        } else {
            TRAVEL
        };
        // The handle may still be on its way to where the press was when the pointer moves on.
        let lag = hold.and_then(|hold| hold.lag.take());
        if let Some(lag) = lag.filter(|_| follows.is_some()) {
            cx.animate("lag", lag, &Transition::Instant);
        }
        let lag = cx.animate("lag", 0.0, &TRAVEL);
        let fraction = (cx.animate("fraction", target, &motion) + lag).clamp(0.0, 1.0);
        if let Some(hold) = hold {
            hold.drawn.set(Some(fraction));
        }

        let state = cx.control_state();
        let lit = enabled && (state.hovered || state.focused || pointer.is_some());
        let hover = cx.animate("hover", f32::from(u8::from(lit)), &HOVER_FADE);
        let grabbed = cx.animate("grabbed", f32::from(u8::from(pointer.is_some())), &RESHAPE);
        let (tone, fill_alpha) = if self.muted {
            (theme.text_secondary, MUTED_FILL_ALPHA)
        } else {
            (theme.accent, FILL_ALPHA)
        };
        let tone = cx.animate("tone", tone, &HOVER_FADE);
        let fill_alpha = cx.animate("fill", fill_alpha, &HOVER_FADE);

        let reach = coordinate(self.reach());
        let scale = cx.scene().scale();
        let track = bounds.inset(0.0, reach).snapped(scale);
        let room = track.width - whole_pixels(HANDLE_WIDTH, scale);
        let along = if theme.is_rtl() {
            1.0 - fraction
        } else {
            fraction
        };
        let mut handle = track.x + along * room;
        if (fraction - target).abs() < f32::EPSILON {
            // Sharp edges, also under the pointer, so taking hold of the handle doesn't move it. On
            // its way to a value it glides between pixels.
            handle = (handle * scale).round() / scale;
        }
        let mut color = lit_fill(tone, Levels { hover, press: 0.0 });
        if !enabled {
            color = faded(color, DISABLED_ALPHA);
        }
        Drawing {
            track,
            handle,
            mark: self
                .previous
                .map(|value| handle_centre(bounds, self.fraction_of(value), theme.is_rtl())),
            held: grabbed,
            color,
            enabled,
            fill_alpha,
            rtl: theme.is_rtl(),
        }
        .paint(cx.scene(), theme);
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let pressed = cx
            .state::<Hold>()
            .is_some_and(|hold| hold.fraction.is_some());
        let lets_go = matches!(
            event,
            Event::PointerReleased { .. } | Event::PointerCancelled
        );
        // A slider disabled while held is let go of all the same.
        if self.on_change.is_none() && !(pressed && lets_go) {
            return Status::Ignored;
        }
        let rtl = cx.theme().is_rtl();
        let bounds = cx.bounds();
        match event {
            Event::PointerPressed {
                x,
                button: PointerButton::Left,
                ..
            } => {
                cx.request_focus();
                let resting = self.fraction_of(self.value);
                let offset = x - handle_centre(bounds, resting, rtl);
                let hold = cx.state_mut::<Hold>();
                hold.moved = false;
                // Before the first press the handle rests at the value.
                hold.drawn.set(hold.drawn.get().or(Some(resting)));
                if offset.abs() <= HANDLE_WIDTH / 2.0 + HANDLE_SLOP {
                    (hold.fraction, hold.offset) = (Some(resting), offset);
                    cx.request_paint();
                } else {
                    let fraction = fraction_at(bounds, *x, rtl);
                    (hold.fraction, hold.offset) = (Some(fraction), 0.0);
                    let value = self.value_at(fraction);
                    self.change(cx, value);
                }
                Status::Handled
            }
            Event::PointerMoved { x, .. } if pressed => {
                let hold = cx.state_mut::<Hold>();
                let fraction = fraction_at(bounds, x - hold.offset, rtl);
                if !hold.moved {
                    hold.moved = true;
                    let lag = hold.drawn.get().zip(hold.fraction);
                    hold.lag.set(lag.map(|(drawn, at)| drawn - at));
                }
                hold.fraction = Some(fraction);
                let value = self.value_at(fraction);
                self.change(cx, value);
                Status::Handled
            }
            Event::PointerReleased {
                button: PointerButton::Left,
                ..
            }
            | Event::PointerCancelled => {
                let hold = cx.state_mut::<Hold>();
                hold.fraction = None;
                hold.moved = false;
                cx.request_paint();
                Status::Handled
            }
            Event::Key(key) if key.pressed => {
                let (start, end) = (*self.range.start(), *self.range.end());
                // In whole steps, so a page moves a slider with few of them too.
                let page = ((end - start) / 10.0 / self.step).round().max(1.0) * self.step;
                let forward = if rtl { -self.step } else { self.step };
                let value = match key.key {
                    Key::ArrowRight => self.value + forward,
                    Key::ArrowLeft => self.value - forward,
                    Key::ArrowUp => self.value + self.step,
                    Key::ArrowDown => self.value - self.step,
                    Key::PageUp => self.value + page,
                    Key::PageDown => self.value - page,
                    Key::Home => start,
                    Key::End => end,
                    _ => return Status::Ignored,
                };
                self.change(cx, value.clamp(start, end));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, KeyEvent, Ui, WidgetExt};
    use std::time::{Duration, Instant};
    use thornyui::{Direction, TextSystem, ThemeOptions, rgba};

    const WIDTH: f32 = 208.0;
    const MIDDLE: f32 = 20.0;
    const NOTHING: [u8; 0] = [];

    /// A 200 pixel travel, so a percent is two pixels, starting at 4.
    fn slider(percent: u16, direction: Direction) -> (Ui<u8>, TextSystem) {
        let mut ui = Ui::new(Theme::new(ThemeOptions {
            direction,
            ..ThemeOptions::default()
        }));
        let mut text = TextSystem::bundled_only();
        ui.set_reduce_motion(true);
        ui.resize(Size::new(WIDTH, 2.0 * MIDDLE), 1.0);
        let slider = super::slider(0.0..=100.0, f32::from(percent)).on_change(whole_percent);
        ui.set_root(slider.name("slider"));
        ui.input(Input::WindowFocused(true), &mut text);
        ui.paint(&mut Scene::new(1.0), &mut text);
        (ui, text)
    }

    fn whole_percent(value: f32) -> u8 {
        u8::try_from(whole(value)).expect("at most 100")
    }

    fn button(ui: &mut Ui<u8>, text: &mut TextSystem, x: f32, pressed: bool) -> Vec<u8> {
        ui.input(Input::PointerMoved { x, y: MIDDLE }, text);
        let button = PointerButton::Left;
        ui.input(Input::PointerButton { button, pressed }, text);
        ui.take_messages()
    }

    fn drag(ui: &mut Ui<u8>, text: &mut TextSystem, x: f32) -> Vec<u8> {
        ui.input(Input::PointerMoved { x, y: MIDDLE }, text);
        ui.take_messages()
    }

    #[test]
    fn taking_hold_of_the_handle_anywhere_leaves_the_value_alone() {
        let (mut ui, mut text) = slider(50, Direction::LeftToRight);
        let (centre, off_centre) = (104.0, 110.0);
        assert_eq!(button(&mut ui, &mut text, off_centre, true), NOTHING);
        assert_eq!(
            drag(&mut ui, &mut text, off_centre + 20.0),
            [60],
            "it moves as far as the pointer does"
        );
        assert_eq!(button(&mut ui, &mut text, off_centre, false), [50]);
        assert_eq!(drag(&mut ui, &mut text, centre + 60.0), NOTHING, "let go");
    }

    #[test]
    fn a_press_on_the_track_brings_the_handle_there_and_drags_it_to_both_ends() {
        let (mut ui, mut text) = slider(50, Direction::LeftToRight);
        assert_eq!(button(&mut ui, &mut text, 44.0, true), [20]);
        assert_eq!(drag(&mut ui, &mut text, 46.0), [21]);
        assert_eq!(drag(&mut ui, &mut text, -300.0), [0]);
        assert_eq!(drag(&mut ui, &mut text, 900.0), [100]);
        assert_eq!(button(&mut ui, &mut text, 900.0, false), NOTHING);
    }

    #[test]
    fn a_finger_that_trembles_on_landing_doesnt_make_the_handle_jump() {
        let (mut ui, mut text) = slider(50, Direction::LeftToRight);
        ui.set_reduce_motion(false);
        button(&mut ui, &mut text, 200.0, true);
        drag(&mut ui, &mut text, 201.0);
        let mut handle = |after| {
            ui.animate_at(Instant::now() + after, &mut text);
            let mut scene = Scene::new(1.0);
            ui.paint(&mut scene, &mut text);
            let image = thornyui::software::render(&scene, 208, 40, rgba(0)).expect("rendered");
            // Only the handle is opaque.
            (0..208)
                .find(|&x| image.pixel(x, 10).expect("inside")[3] > 250)
                .expect("a handle")
        };
        let landing = handle(Duration::ZERO);
        assert!((95..130).contains(&landing), "it starts at {landing}");
        let settled = handle(Duration::from_secs(1));
        assert!((190..200).contains(&settled), "it ends at {settled}");
    }

    #[test]
    fn a_cancelled_touch_lets_go() {
        let (mut ui, mut text) = slider(50, Direction::LeftToRight);
        button(&mut ui, &mut text, 44.0, true);
        ui.input(Input::PointerLeft, &mut text);
        assert_eq!(drag(&mut ui, &mut text, 184.0), NOTHING);
    }

    #[test]
    fn right_to_left_mirrors_the_pointer_and_the_sideways_arrows() {
        let (mut ui, mut text) = slider(50, Direction::RightToLeft);
        assert_eq!(button(&mut ui, &mut text, 44.0, true), [80]);
        button(&mut ui, &mut text, 44.0, false);
        let mut press = |key| {
            ui.input(Input::Key(KeyEvent::press(key, None)), &mut text);
            ui.take_messages()
        };
        assert_eq!(press(Key::ArrowRight), [79]);
        assert_eq!(press(Key::ArrowUp), [80]);
        assert_eq!(press(Key::PageDown), [70]);
        assert_eq!(press(Key::End), [100]);
        assert_eq!(press(Key::End), NOTHING, "already there");
        assert_eq!(press(Key::Home), [0]);
    }

    #[test]
    fn a_value_past_the_end_shows_as_full_and_keys_dont_raise_it() {
        let (mut ui, mut text) = slider(140, Direction::LeftToRight);
        assert_eq!(button(&mut ui, &mut text, 204.0, true), NOTHING);
        button(&mut ui, &mut text, 204.0, false);
        ui.input(Input::Key(KeyEvent::press(Key::ArrowUp, None)), &mut text);
        assert_eq!(ui.take_messages(), NOTHING);
    }

    fn render(handle: f32, mark: Option<f32>, held: f32) -> thornyui::Image {
        let theme = Theme::new(ThemeOptions::default());
        let mut scene = Scene::new(1.0);
        Drawing {
            track: Bounds::new(0.0, 6.0, WIDTH, 28.0),
            handle,
            mark,
            held,
            color: theme.accent,
            enabled: true,
            fill_alpha: FILL_ALPHA,
            rtl: false,
        }
        .paint(&mut scene, &theme);
        thornyui::software::render(&scene, 208, 40, rgba(0)).expect("rendered")
    }

    #[test]
    fn the_handle_stands_apart_and_is_taller_and_slimmer_while_held() {
        let alpha = |image: &thornyui::Image, x, y| image.pixel(x, y).expect("inside")[3];
        let (resting, held) = (render(100.0, None, 0.0), render(100.0, None, 1.0));
        let clear =
            |image| -> Vec<u32> { (0..208).filter(|&x| alpha(image, x, 20) == 0).collect() };
        assert_eq!(clear(&resting), [96, 97, 98, 99, 108, 109, 110, 111]);
        assert_eq!(clear(&held), [96, 97, 98, 99, 100, 107, 108, 109, 110, 111]);
        assert_eq!(alpha(&resting, 104, 5), 0, "as tall as the track at rest");
        assert!(alpha(&resting, 104, 6) > 0);
        assert!(alpha(&held, 104, 3) > 0, "it grows past the track");
        assert_eq!(alpha(&held, 104, 0), 0, "but not out of the slider");
    }

    #[test]
    fn the_handle_reaches_both_ends_of_the_track() {
        for (percent, inked) in [(0, 0..8), (100, 200..208)] {
            let (mut ui, mut text) = slider(percent, Direction::LeftToRight);
            let mut scene = Scene::new(1.0);
            ui.paint(&mut scene, &mut text);
            let image = thornyui::software::render(&scene, 208, 40, rgba(0)).expect("rendered");
            // Only the handle is opaque.
            let handle: Vec<u32> = (0..208)
                .filter(|&x| image.pixel(x, 20).expect("inside")[3] > 250)
                .collect();
            assert_eq!(handle, inked.collect::<Vec<_>>(), "{percent} %");
        }
    }

    #[test]
    fn taking_hold_of_the_handle_moves_nothing_else() {
        for scale in [1.0, 1.2, 1.25, 1.5, 2.0] {
            for percent in [0_u8, 3, 37, 50, 81, 100] {
                let (mut ui, mut text) = slider(percent.into(), Direction::LeftToRight);
                ui.resize(Size::new(WIDTH, 2.0 * MIDDLE), scale);
                let (width, height) = (whole(WIDTH * scale), whole(2.0 * MIDDLE * scale));
                // The opacity along the middle; the color changes under the pointer.
                let mut row = |ui: &mut Ui<u8>| -> Vec<u8> {
                    let mut scene = Scene::new(scale);
                    ui.paint(&mut scene, &mut text);
                    let image = thornyui::software::render(&scene, width, height, rgba(0));
                    let image = image.expect("rendered");
                    (0..width)
                        .map(|x| image.pixel(x, height / 2).expect("inside")[3])
                        .collect()
                };
                let resting = row(&mut ui);
                let mut events = TextSystem::bundled_only();
                let x = 4.0 + 2.0 * f32::from(percent);
                assert_eq!(button(&mut ui, &mut events, x, true), NOTHING);
                let held = row(&mut ui);
                let solid = |row: &[u8]| {
                    let first = row.iter().position(|&alpha| alpha > 250);
                    first.zip(row.iter().rposition(|&alpha| alpha > 250))
                };
                let (left, right) = solid(&resting).expect("a handle");
                let (held_left, held_right) = solid(&held).expect("a handle");
                assert_eq!(held_left - left, right - held_right, "{scale} {percent}");
                assert!(held_left > left, "{scale} {percent}: slimmer");
                assert_eq!(held[..left], resting[..left], "{scale} {percent}");
                assert_eq!(held[right + 1..], resting[right + 1..], "{scale} {percent}");
            }
        }
    }

    fn whole(length: f32) -> u32 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small positive length"
        )]
        let pixels = length.round() as u32;
        pixels
    }

    #[test]
    fn the_mark_shows_at_the_previous_value_once_the_handle_has_left_it() {
        let marked = |handle, held| {
            let with = render(handle, Some(104.0), held);
            let without = render(handle, None, held);
            (0..208)
                .filter(|&x| with.pixel(x, 20) != without.pixel(x, 20))
                .collect::<Vec<_>>()
        };
        let mark = [102, 103, 104, 105];
        assert_eq!(marked(56.0, 0.0), mark, "on the empty track");
        assert_eq!(marked(156.0, 1.0), mark, "on the fill");
        assert_eq!(marked(100.0, 0.0), [0; 0], "under the handle");
        assert_eq!(marked(108.0, 0.0), [0; 0], "in the handle's gap");
    }

    #[test]
    fn values_snap_to_their_step_inside_their_range() {
        let slider = super::slider::<()>(0.0..=10.0, 3.3).step(0.5);
        assert!((slider.value_at(0.33) - 3.5).abs() < 1e-5);
        assert!((slider.value_at(2.0) - 10.0).abs() < 1e-5);
        assert!((slider.value_at(-1.0)).abs() < 1e-5);
        assert!((slider.fraction_of(slider.value) - 0.33).abs() < 1e-5);
        let broken = super::slider::<()>(5.0..=5.0, 9.0);
        assert!(
            (broken.value - 1.0).abs() < 1e-5,
            "an empty range becomes 0 to 1"
        );
        let unmarked = super::slider::<()>(0.0..=1.0, 0.5).previous(Some(f32::NAN));
        assert_eq!(unmarked.previous, None);
    }

    /// The columns of the solid handle in a frame of `ui`, by its middle row.
    fn handle_columns(ui: &mut Ui<u8>, text: &mut TextSystem) -> Vec<u32> {
        let mut scene = Scene::new(1.0);
        ui.paint(&mut scene, text);
        let image = thornyui::software::render(&scene, 208, 40, rgba(0)).expect("rendered");
        (0..208)
            .filter(|&x| image.pixel(x, 20).expect("inside")[3] > 250)
            .collect()
    }

    #[test]
    fn a_held_handle_stops_at_steps_that_are_far_apart() {
        let (mut ui, mut text) = slider(0, Direction::LeftToRight);
        // Four steps of 50 pixels.
        let coarse = super::slider(0.0..=4.0, 2.0).step(1.0);
        ui.set_root(coarse.on_change(whole_percent).name("slider"));
        ui.paint(&mut Scene::new(1.0), &mut text);
        assert_eq!(button(&mut ui, &mut text, 104.0, true), NOTHING);
        assert_eq!(drag(&mut ui, &mut text, 120.0), NOTHING);
        let stays = handle_columns(&mut ui, &mut text);
        assert_eq!(stays, (101..107).collect::<Vec<_>>());
        assert_eq!(drag(&mut ui, &mut text, 135.0), [3]);
        let moves = handle_columns(&mut ui, &mut text);
        assert_eq!(moves, (151..157).collect::<Vec<_>>());
    }

    #[test]
    fn a_disabled_slider_takes_no_input_and_is_fainter() {
        let (mut ui, mut text) = slider(0, Direction::LeftToRight);
        ui.set_root(super::slider::<u8>(0.0..=100.0, 50.0).name("slider"));
        assert_eq!(button(&mut ui, &mut text, 44.0, true), NOTHING);
        assert_eq!(drag(&mut ui, &mut text, 60.0), NOTHING);
        assert_eq!(handle_columns(&mut ui, &mut text), [0_u32; 0]);
    }

    #[test]
    fn disabling_a_held_slider_lets_go_of_it() {
        let (mut ui, mut text) = slider(50, Direction::LeftToRight);
        let enabled = || super::slider(0.0..=100.0, 50.0).on_change(whole_percent);
        button(&mut ui, &mut text, 104.0, true);
        ui.set_root(super::slider::<u8>(0.0..=100.0, 50.0).name("slider"));
        assert_eq!(drag(&mut ui, &mut text, 150.0), NOTHING);
        button(&mut ui, &mut text, 150.0, false);
        ui.set_root(enabled().name("slider"));
        assert_eq!(drag(&mut ui, &mut text, 60.0), NOTHING);
        let resting = handle_columns(&mut ui, &mut text);
        assert_eq!(resting, (100..108).collect::<Vec<_>>());
    }

    #[test]
    fn page_keys_move_at_least_one_step() {
        let (mut ui, mut text) = slider(0, Direction::LeftToRight);
        let coarse = super::slider(0.0..=4.0, 2.0).step(1.0);
        ui.set_root(coarse.on_change(whole_percent).name("slider"));
        button(&mut ui, &mut text, 104.0, true);
        button(&mut ui, &mut text, 104.0, false);
        ui.input(Input::Key(KeyEvent::press(Key::PageUp, None)), &mut text);
        assert_eq!(ui.take_messages(), [3]);
    }
}
