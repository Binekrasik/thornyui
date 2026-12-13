use crate::{
    event::{Cursor, Event, PointerButton},
    scroll::VelocityTracker,
    ui::{Axis, Element, EventCx, Frame, LayoutCx, PaintCx, Size, Status, Widget},
};
use std::time::Instant;
use thornyui::{
    Bounds,
    anim::{Animatable, Animated, Components, Keyframes, Spring, Transition, lerp, snap_to_pixels},
};

/// How an element shows on top of where layout puts it: moved by `x` and `y` logical pixels and
/// drawn at `opacity`. Motion effects such as [`Motion::enter`], [`Motion::play`] and
/// [`Motion::scroll_effect`] animate poses; several poses combine by adding their offsets and
/// multiplying their opacities.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Horizontal offset in logical pixels.
    pub x: f32,
    /// Vertical offset in logical pixels.
    pub y: f32,
    /// Opacity from 0 to 1.
    pub opacity: f32,
}

impl Default for Pose {
    fn default() -> Self {
        Self::REST
    }
}

impl Pose {
    /// Where layout puts the element, fully opaque.
    pub const REST: Self = Self {
        x: 0.0,
        y: 0.0,
        opacity: 1.0,
    };

    /// Moved by `x` and `y`, fully opaque.
    pub const fn offset(x: f32, y: f32) -> Self {
        Self { x, y, opacity: 1.0 }
    }

    /// In place at `opacity`.
    pub const fn faded(opacity: f32) -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            opacity,
        }
    }

    /// This pose moved by another's offset and faded by its opacity.
    #[must_use]
    pub fn then(self, other: Self) -> Self {
        Self {
            x: self.x + other.x,
            y: self.y + other.y,
            opacity: self.opacity * other.opacity,
        }
    }
}

impl Animatable for Pose {
    type Vector = Components<3>;

    fn to_vector(self) -> Components<3> {
        Components([self.x, self.y, self.opacity])
    }

    fn from_vector(vector: Components<3>) -> Self {
        let [x, y, opacity] = vector.0;
        Self {
            x,
            y,
            opacity: opacity.clamp(0.0, 1.0),
        }
    }
}

/// Where a drag of a [`Motion`] is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DragPhase {
    /// The pointer, finger or stylus went down on the element.
    Start,
    /// It moved.
    Move,
    /// It let go, and the element is on its way back to where layout puts it.
    End,
}

/// A step of a drag of a [`Motion`], as [`Motion::on_drag`] reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragUpdate {
    /// Where the drag is in its life.
    pub phase: DragPhase,
    /// How far the drag moved the element from where layout puts it, in logical pixels.
    pub offset: (f32, f32),
    /// How fast it moved just now, in logical pixels per second.
    pub velocity: (f32, f32),
}

/// Which way a [`Motion`] may be dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragAxes {
    Both,
    Along(Axis),
}

/// A drag in progress.
#[derive(Clone, Debug)]
struct DragState {
    start: (f32, f32),
    offset: (f32, f32),
    tracker: [VelocityTracker; 2],
}

/// What a [`Motion`] keeps between frames.
#[derive(Clone, Debug, Default)]
struct MotionState {
    /// Where layout puts the element, in layout space, animating toward each new position.
    rect: Option<Animated<Bounds>>,
    /// The entrance, from the starting pose to rest.
    appear: Option<Animated<Pose>>,
    /// 1 while shown, 0 while hidden.
    presence: Option<Animated<f32>>,
    opacity: Option<Animated<f32>>,
    /// The trigger the timeline last played for, and when it started.
    play: Option<(u64, Instant)>,
    drag: Option<DragState>,
    /// Whether the exit finished and was reported.
    exited: bool,
    /// The opacity painting draws the element at, from the last arrangement.
    painted_opacity: f32,
}

/// A wrapper that animates how its child moves, resizes, appears and disappears.
///
/// Layout animation is on by default: when a rebuild or a resize lays the child out somewhere
/// else or at another size, it moves and resizes there with [`Motion::layout`]'s transition
/// instead of jumping, laying out its content at each step so text rewraps as it would at that
/// size. Scrolling and the motion of animated ancestors do not count as moving. Give the
/// element a [key](Element::key) where siblings come and go, so it keeps its identity.
///
/// On top of layout, poses move and fade the element without changing its layout: an
/// [entrance](Motion::enter), an [exit](Motion::hidden), [keyframes](Motion::play), a
/// [scroll-driven effect](Motion::scroll_effect) and a [drag](Motion::draggable). They all
/// combine: a dragged element follows the finger exactly while a resize that started before
/// keeps animating, and when it is let go it springs back to its place with the speed it was
/// thrown at.
///
/// Offsets snap to whole physical pixels, so a moving element draws exactly the pixels it
/// draws at rest, shifted. Opacity fades the element as one picture, as CSS `opacity` does.
///
/// ```
/// use std::time::Duration;
/// use thornyui::anim::{Spring, Transition};
/// use thornyui_widgets::{Element, WidgetExt, widgets::{Enter, Pose, motion, text}};
///
/// # #[derive(Clone)] enum Message { Removed(u32) }
/// fn row(id: u32, label: &str, removing: bool) -> Element<Message> {
///     motion(text(label))
///         .layout(Transition::spring(Spring::SNAPPY))
///         .enter(Enter::new(Pose { x: 0.0, y: 12.0, opacity: 0.0 }, Transition::millis(250)))
///         .hidden(removing)
///         .collapse()
///         .on_hidden(move || Message::Removed(id))
///         .key(id)
/// }
/// ```
pub struct Motion<M> {
    child: [Element<M>; 1],
    layout: Transition,
    offset: (f32, f32),
    opacity: f32,
    fade: Transition,
    enter: Option<Enter>,
    hidden: bool,
    exit: Pose,
    presence: Transition,
    collapse: bool,
    collapse_axis: Axis,
    /// Clip active during the last arrangement when collapsing (`presence < 1.0`).
    collapse_clip: Option<Bounds>,
    on_hidden: Option<Box<dyn Fn() -> M>>,
    play: Option<(Keyframes<Pose>, u64)>,
    scroll_effect: Option<(Keyframes<Pose>, Axis)>,
    drag: Option<DragAxes>,
    release: Spring,
    on_drag: Option<Box<dyn Fn(DragUpdate) -> M>>,
}

/// How a [`Motion`] arrives the first time it shows: from `from` to rest with `transition`.
#[derive(Clone, Debug, PartialEq)]
pub struct Enter {
    /// The pose it starts in.
    pub from: Pose,
    /// How it comes to rest. A delay staggers a list's entrances.
    pub transition: Transition,
}

impl Enter {
    /// An entrance from `from` with `transition`.
    pub const fn new(from: Pose, transition: Transition) -> Self {
        Self { from, transition }
    }

    /// A fade in with `transition`.
    pub const fn fade(transition: Transition) -> Self {
        Self::new(Pose::faded(0.0), transition)
    }
}

/// Wraps `child` in a [`Motion`] that animates its layout changes on a smooth spring.
pub fn motion<M>(child: impl Into<Element<M>>) -> Motion<M> {
    Motion {
        child: [child.into()],
        layout: Transition::spring(Spring::SMOOTH),
        offset: (0.0, 0.0),
        opacity: 1.0,
        fade: Transition::millis(200),
        enter: None,
        hidden: false,
        exit: Pose::faded(0.0),
        presence: Transition::millis(250),
        collapse: false,
        collapse_axis: Axis::Vertical,
        collapse_clip: None,
        on_hidden: None,
        play: None,
        scroll_effect: None,
        drag: None,
        release: Spring::SNAPPY,
        on_drag: None,
    }
}

impl<M> Motion<M> {
    /// How the element moves and resizes when layout changes; [`Transition::Instant`] turns
    /// layout animation off.
    #[must_use]
    pub fn layout(mut self, transition: Transition) -> Self {
        self.layout = transition;
        self
    }

    /// Moves the element by `x` and `y` logical pixels from where layout puts it, as part of its
    /// layout: a change animates like any other layout change. Free-floating elements, such as
    /// cards on a board, place themselves with an offset.
    #[must_use]
    pub const fn offset(mut self, x: f32, y: f32) -> Self {
        self.offset = (x, y);
        self
    }

    /// Draws the element at `opacity`, from 0 to 1, fading to each new value with
    /// [`Motion::fade`]'s transition.
    #[must_use]
    pub const fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// How opacity changes; 200 ms unless set.
    #[must_use]
    pub fn fade(mut self, transition: Transition) -> Self {
        self.fade = transition;
        self
    }

    /// How the element arrives the first time it shows.
    #[must_use]
    pub fn enter(mut self, enter: Enter) -> Self {
        self.enter = Some(enter);
        self
    }

    /// Hides the element: it animates to its [exit pose](Motion::exit) with
    /// [`Motion::presence`]'s transition and stops taking input at once. Showing it again
    /// reverses the animation from wherever it is.
    #[must_use]
    pub const fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// The pose a hidden element goes to; fully transparent in place unless set.
    #[must_use]
    pub const fn exit(mut self, pose: Pose) -> Self {
        self.exit = pose;
        self
    }

    /// How the element hides and shows; 250 ms unless set.
    #[must_use]
    pub fn presence(mut self, transition: Transition) -> Self {
        self.presence = transition;
        self
    }

    /// Makes a hidden element give up its space along its parent's vertical axis as it hides,
    /// so the elements after it close the gap, like a list row being removed. The content keeps
    /// its size and is clipped.
    #[must_use]
    pub const fn collapse(mut self) -> Self {
        self.collapse = true;
        self.collapse_axis = Axis::Vertical;
        self
    }

    /// [`Motion::collapse`] along `axis`.
    #[must_use]
    pub const fn collapse_along(mut self, axis: Axis) -> Self {
        self.collapse = true;
        self.collapse_axis = axis;
        self
    }

    /// Sends `message` once a hidden element finishes hiding, for example to remove it from the
    /// application's state.
    #[must_use]
    pub fn on_hidden(mut self, message: impl Fn() -> M + 'static) -> Self {
        self.on_hidden = Some(Box::new(message));
        self
    }

    /// Plays `keyframes` when the element first shows and again whenever `trigger` changes,
    /// such as a shake each time a counter of failed attempts goes up. An endless timeline
    /// keeps the window drawing every frame while the element lives. With reduced motion the
    /// keyframes do not play.
    #[must_use]
    pub fn play(mut self, keyframes: Keyframes<Pose>, trigger: u64) -> Self {
        self.play = Some((keyframes, trigger));
        self
    }

    /// Poses the element by how far it has scrolled through the viewport of the nearest scroll
    /// container along `axis`, like CSS `animation-timeline: view()`: progress 0 when its
    /// leading edge enters at the viewport's end, 1 when its trailing edge leaves at the
    /// start. The keyframes' timing is ignored; only their positions count.
    #[must_use]
    pub fn scroll_effect(mut self, keyframes: Keyframes<Pose>, axis: Axis) -> Self {
        self.scroll_effect = Some((keyframes, axis));
        self
    }

    /// Lets a mouse, finger or stylus drag the element along both axes. Interactive children,
    /// such as buttons, keep their own presses. When let go, the element springs back to where
    /// layout puts it, starting with the speed it was thrown at; move it there in
    /// [`Motion::on_drag`] to drop it in place.
    #[must_use]
    pub const fn draggable(mut self) -> Self {
        self.drag = Some(DragAxes::Both);
        self
    }

    /// [`Motion::draggable`] along `axis` only.
    #[must_use]
    pub const fn draggable_along(mut self, axis: Axis) -> Self {
        self.drag = Some(DragAxes::Along(axis));
        self
    }

    /// The spring a dragged element returns on; [`Spring::SNAPPY`] unless set.
    #[must_use]
    pub const fn release(mut self, spring: Spring) -> Self {
        self.release = spring;
        self
    }

    /// Sends a message for each step of a drag.
    #[must_use]
    pub fn on_drag(mut self, message: impl Fn(DragUpdate) -> M + 'static) -> Self {
        self.on_drag = Some(Box::new(message));
        self
    }

    /// How far the element shows along the collapsing axis, from 0 to 1.
    fn presence_at(&self, state: &mut MotionState, now: Instant, reduce_motion: bool) -> f32 {
        let target = if self.hidden { 0.0 } else { 1.0 };
        let presence = state.presence.get_or_insert_with(|| Animated::new(target));
        if reduce_motion {
            presence.snap(target);
        } else {
            presence.animate_to(target, &self.presence, now);
        }
        presence.value(now).clamp(0.0, 1.0)
    }

    /// The pose of every effect at `now`, and whether any of them is still moving.
    fn pose_at(
        &self,
        state: &mut MotionState,
        cx: &LayoutCx<'_>,
        slot: Bounds,
        presence: f32,
    ) -> (Pose, bool) {
        let now = cx.now();
        let mut pose = lerp(self.exit, Pose::REST, presence);
        let mut moving = false;
        if let Some(appear) = &mut state.appear {
            pose = pose.then(appear.value(now));
            moving |= appear.settle(now);
        }
        if let Some((keyframes, trigger)) = self.play.as_ref().filter(|_| !cx.reduce_motion()) {
            let start = match state.play {
                Some((played, start)) if played == *trigger => start,
                _ => {
                    state.play = Some((*trigger, now));
                    now
                }
            };
            let elapsed = now.saturating_duration_since(start);
            if let Some(frame) = keyframes.try_sample(elapsed) {
                pose = pose.then(frame);
            }
            moving |= !keyframes.is_finished(elapsed);
        }
        if let (Some((keyframes, axis)), Some(viewport)) = (&self.scroll_effect, cx.frame.viewport)
        {
            let progress = match axis {
                Axis::Vertical => thornyui::anim::progress(
                    viewport.bottom() - slot.y,
                    0.0,
                    viewport.height + slot.height,
                ),
                Axis::Horizontal => thornyui::anim::progress(
                    viewport.right() - slot.x,
                    0.0,
                    viewport.width + slot.width,
                ),
            };
            if let Some(frame) = keyframes.try_sample_progress(progress) {
                pose = pose.then(frame);
            }
        }
        if let Some(drag) = &state.drag {
            pose = pose.then(Pose::offset(drag.offset.0, drag.offset.1));
        }
        (pose, moving)
    }

    /// The clip rectangle along [`Self::collapse_axis`] when actively collapsing, anchored at the
    /// animated layout position so concurrent layout animations and cross-axis poses stay unclipped.
    fn compute_collapse_clip(
        &self,
        collapsing: bool,
        bounds: Bounds,
        visual: (f32, f32),
    ) -> Option<Bounds> {
        collapsing.then(|| match self.collapse_axis {
            Axis::Vertical => Bounds::new(
                Bounds::EVERYTHING.x,
                visual.1,
                Bounds::EVERYTHING.width,
                bounds.height,
            ),
            Axis::Horizontal => Bounds::new(
                visual.0,
                Bounds::EVERYTHING.y,
                bounds.width,
                Bounds::EVERYTHING.height,
            ),
        })
    }

    fn emit_drag(&self, cx: &mut EventCx<'_, M>, update: DragUpdate)
    where
        M: 'static,
    {
        if let Some(on_drag) = &self.on_drag {
            cx.emit(on_drag(update));
        }
    }

    fn handle_drag(&self, cx: &mut EventCx<'_, M>, event: &Event) -> Status
    where
        M: 'static,
    {
        let axis = match self.drag {
            Some(DragAxes::Both) if !self.hidden => None,
            Some(DragAxes::Along(axis)) if !self.hidden => Some(axis),
            _ => return Status::Ignored,
        };
        let now = cx.now();
        match *event {
            Event::PointerPressed {
                x,
                y,
                button: PointerButton::Left,
                ..
            } => {
                cx.capture_drag();
                cx.state_mut::<MotionState>().drag = Some(DragState {
                    start: (x, y),
                    offset: (0.0, 0.0),
                    tracker: [VelocityTracker::default(), VelocityTracker::default()],
                });
                self.emit_drag(
                    cx,
                    DragUpdate {
                        phase: DragPhase::Start,
                        offset: (0.0, 0.0),
                        velocity: (0.0, 0.0),
                    },
                );
                cx.request_arrange();
                Status::Handled
            }
            Event::PointerMoved { x, y } => {
                let state = cx.state_mut::<MotionState>();
                let Some(drag) = &mut state.drag else {
                    return Status::Ignored;
                };
                let offset = (
                    if axis == Some(Axis::Vertical) {
                        0.0
                    } else {
                        x - drag.start.0
                    },
                    if axis == Some(Axis::Horizontal) {
                        0.0
                    } else {
                        y - drag.start.1
                    },
                );
                drag.tracker[0].add_delta(offset.0 - drag.offset.0, now);
                drag.tracker[1].add_delta(offset.1 - drag.offset.1, now);
                drag.offset = offset;
                let velocity = (drag.tracker[0].velocity(now), drag.tracker[1].velocity(now));
                self.emit_drag(
                    cx,
                    DragUpdate {
                        phase: DragPhase::Move,
                        offset,
                        velocity,
                    },
                );
                cx.request_arrange();
                Status::Handled
            }
            Event::PointerReleased {
                button: PointerButton::Left,
                ..
            }
            | Event::PointerCancelled => {
                let reduce_motion = cx.reduce_motion();
                let state = cx.state_mut::<MotionState>();
                let Some(drag) = state.drag.take() else {
                    return Status::Ignored;
                };
                let velocity = (drag.tracker[0].velocity(now), drag.tracker[1].velocity(now));
                if let Some(rect) = &mut state.rect {
                    // Carry the dragged position into the layout animation, which springs it
                    // home with the release velocity.
                    let home = rect.target();
                    let mut dropped = home;
                    dropped.x += drag.offset.0;
                    dropped.y += drag.offset.1;
                    rect.jump_target(dropped);
                    if reduce_motion {
                        rect.snap(home);
                    } else {
                        let speed = Components([velocity.0, velocity.1, 0.0, 0.0]);
                        rect.spring_to(home, self.release, speed, now);
                    }
                }
                self.emit_drag(
                    cx,
                    DragUpdate {
                        phase: DragPhase::End,
                        offset: drag.offset,
                        velocity,
                    },
                );
                cx.request_arrange();
                Status::Handled
            }
            _ => Status::Ignored,
        }
    }
}

impl<M: 'static> Widget<M> for Motion<M> {
    fn children(&self) -> &[Element<M>] {
        &self.child
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.child
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let size = self.child[0].measure(cx, available);
        if !self.collapse {
            return size;
        }
        let (now, reduce_motion) = (cx.now(), cx.reduce_motion());
        let presence = self.presence_at(cx.state_mut::<MotionState>(), now, reduce_motion);
        match self.collapse_axis {
            Axis::Vertical => Size::new(size.width, size.height * presence),
            Axis::Horizontal => Size::new(size.width * presence, size.height),
        }
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        let (now, scale, reduce_motion, frame) =
            (cx.now(), cx.scale(), cx.reduce_motion(), cx.frame);
        let presence = self.presence_at(cx.state_mut::<MotionState>(), now, reduce_motion);
        let collapsing = self.collapse && presence < 1.0;
        // A collapsing child keeps its own size and is clipped to the shrinking slot.
        let mut slot = bounds;
        if collapsing {
            match self.collapse_axis {
                Axis::Vertical => {
                    let proposal = Size::new(bounds.width, f32::INFINITY);
                    slot.height = self.child[0].measure(cx, proposal).height;
                }
                Axis::Horizontal => {
                    let proposal = Size::new(f32::INFINITY, bounds.height);
                    slot.width = self.child[0].measure(cx, proposal).width;
                }
            }
        }
        let layout = Bounds::new(
            slot.x - frame.shift.0 + self.offset.0,
            slot.y - frame.shift.1 + self.offset.1,
            slot.width,
            slot.height,
        );
        let mut state = std::mem::take(cx.state_mut::<MotionState>());
        let rect = state.rect.get_or_insert_with(|| Animated::new(layout));
        if frame.resizing || reduce_motion {
            rect.jump_target(layout);
            if reduce_motion {
                rect.snap(layout);
            }
        } else {
            rect.animate_to(layout, &self.layout, now);
        }
        let mut moving = rect.settle(now);
        let shown = rect.value(now);
        if state.appear.is_none() {
            let mut appear = Animated::new(Pose::REST);
            if let Some(enter) = self.enter.as_ref().filter(|_| !reduce_motion) {
                appear.snap(enter.from);
                appear.animate_to(Pose::REST, &enter.transition, now);
            }
            state.appear = Some(appear);
        } else if reduce_motion && let Some(appear) = &mut state.appear {
            appear.snap(Pose::REST);
        }
        let (pose, posing) = self.pose_at(&mut state, cx, slot, presence);
        moving |= posing;
        let opacity = state
            .opacity
            .get_or_insert_with(|| Animated::new(self.opacity));
        if reduce_motion {
            opacity.snap(self.opacity);
        } else {
            opacity.animate_to(self.opacity, &self.fade, now);
        }
        moving |= opacity.settle(now);
        state.painted_opacity = (opacity.value(now) * pose.opacity).clamp(0.0, 1.0);
        let presence_moving = state
            .presence
            .as_mut()
            .is_some_and(|presence| presence.settle(now));
        moving |= presence_moving;
        if !self.hidden {
            state.exited = false;
        }
        let visual = (
            slot.x + self.offset.0 + snap_to_pixels(shown.x - layout.x, scale),
            slot.y + self.offset.1 + snap_to_pixels(shown.y - layout.y, scale),
        );
        self.collapse_clip = self.compute_collapse_clip(collapsing, bounds, visual);
        // Whole physical pixels, so the content draws the same pixels it does at rest.
        let presented = Bounds::new(
            slot.x + self.offset.0 + snap_to_pixels(shown.x - layout.x + pose.x, scale),
            slot.y + self.offset.1 + snap_to_pixels(shown.y - layout.y + pose.y, scale),
            slot.width + snap_to_pixels(shown.width - layout.width, scale),
            slot.height + snap_to_pixels(shown.height - layout.height, scale),
        );
        let needs_exit_report =
            self.hidden && self.on_hidden.is_some() && !state.exited && !presence_moving;
        *cx.state_mut::<MotionState>() = state;
        if moving || needs_exit_report {
            cx.request_animation_frame();
        }
        if presence_moving && self.collapse {
            cx.request_relayout();
        }
        let resizing = (presented.width - slot.width).abs() > 1e-4
            || (presented.height - slot.height).abs() > 1e-4;
        let inner = Frame {
            shift: (
                frame.shift.0 + presented.x - bounds.x,
                frame.shift.1 + presented.y - bounds.y,
            ),
            resizing: frame.resizing || resizing,
            viewport: frame.viewport,
        };
        cx.arrange_in(&mut self.child[0], presented, inner);
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let opacity = cx
            .state::<MotionState>()
            .map_or(1.0, |state| state.painted_opacity);
        if opacity <= 0.0 {
            return;
        }
        if let Some(clip) = self.collapse_clip {
            if clip.is_empty() {
                return;
            }
            cx.scene().push_clip(clip);
        }
        cx.scene().push_opacity(opacity);
        self.child[0].paint(cx);
        cx.scene().pop_opacity();
        if self.collapse_clip.is_some() {
            cx.scene().pop_clip();
        }
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        if let Event::AnimationFrame { now } = *event {
            let state = cx.state_mut::<MotionState>();
            let gone = state
                .presence
                .as_ref()
                .is_some_and(|presence| !presence.is_animating(now) && presence.target() <= 0.0);
            if self.hidden && gone && !state.exited {
                state.exited = true;
                if let Some(on_hidden) = &self.on_hidden {
                    cx.emit(on_hidden());
                }
            }
            cx.request_arrange();
            return Status::Handled;
        }
        self.handle_drag(cx, event)
    }

    fn flex(&self, axis: Axis) -> f32 {
        self.child[0].flex(axis)
    }

    fn shrink(&self, axis: Axis) -> f32 {
        self.child[0].shrink(axis)
    }

    fn main_axis_only(&self) -> bool {
        self.child[0].main_axis_only()
    }

    fn interactive(&self) -> bool {
        self.drag.is_some() && !self.hidden
    }

    fn clip_bounds(&self, _bounds: Bounds) -> Option<Bounds> {
        self.collapse_clip
    }

    fn hit_bounds(&self, _bounds: Bounds) -> Bounds {
        // The content shows where its offset, drag and animations put it, not in the slot.
        let shown = self.child[0].bounds();
        match self.collapse_clip {
            Some(clip) => shown.intersect(clip),
            None => shown,
        }
    }

    fn inert_children(&self) -> usize {
        usize::from(self.hidden)
    }

    fn cursor(&self) -> Cursor {
        if self.drag.is_some() {
            Cursor::Grab
        } else {
            Cursor::Default
        }
    }

    fn kind(&self) -> &'static str {
        "motion"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Input, PointerButton, Ui, WidgetExt,
        scroll::ScrollAlign,
        vstack,
        widgets::{container, multiline_text, scroll_view, text},
    };
    use std::time::Duration;
    use thornyui::{TextSystem, Theme, ThemeOptions};

    #[derive(Clone, Debug, PartialEq)]
    enum Message {
        Hidden,
        Drag(DragPhase),
    }

    /// A window driven with explicit timestamps.
    struct Rig {
        ui: Ui<Message>,
        text: TextSystem,
        start: Instant,
        now: Instant,
    }

    impl Rig {
        fn new(root: Element<Message>, scale: f32) -> Self {
            let mut ui = Ui::new(Theme::new(ThemeOptions::default()));
            ui.resize(Size::new(400.0, 300.0), scale);
            let mut text = TextSystem::bundled_only();
            let start = Instant::now();
            ui.animate_at(start, &mut text);
            ui.set_root(root);
            ui.layout(&mut text);
            Self {
                ui,
                text,
                start,
                now: start,
            }
        }

        fn rebuild(&mut self, root: Element<Message>) {
            self.ui.set_root(root);
            self.ui.layout(&mut self.text);
        }

        /// Advances to `millis` after the start and runs that frame.
        fn at(&mut self, millis: u64) {
            self.now = self.start + Duration::from_millis(millis);
            self.ui.animate_at(self.now, &mut self.text);
            self.ui.layout(&mut self.text);
        }

        fn input(&mut self, input: Input) {
            self.ui.input_at(input, self.now, &mut self.text);
            self.ui.layout(&mut self.text);
        }

        fn bounds(&mut self, name: &str) -> Bounds {
            self.ui.layout(&mut self.text);
            self.ui.find_named(name).expect("a named element").1
        }

        fn painted_opacity(&mut self, name: &str) -> f32 {
            let id = self.ui.find_named(name).expect("a named element").0;
            self.ui
                .widget_state::<MotionState>(id)
                .map_or(1.0, |state| state.painted_opacity)
        }
    }

    fn below(gap: f32, content: Element<Message>) -> Element<Message> {
        vstack![container(text("")).height(gap), content].into()
    }

    fn card(gap: f32) -> Element<Message> {
        below(
            gap,
            motion(text("Card").name("card"))
                .layout(Transition::millis(200))
                .into(),
        )
    }

    #[test]
    fn layout_changes_glide_to_the_new_place_on_whole_pixels() {
        let mut rig = Rig::new(card(0.0), 1.5);
        let start = rig.bounds("card");
        rig.rebuild(card(100.0));
        assert_eq!(rig.bounds("card").y, start.y, "starts where it was");
        rig.at(100);
        let middle = rig.bounds("card");
        assert!(
            middle.y > start.y && middle.y < start.y + 100.0,
            "{middle:?}"
        );
        let pixels = (middle.y - (start.y + 100.0)) * 1.5;
        assert!(
            (pixels - pixels.round()).abs() < 1e-3,
            "on the pixel grid: {pixels}"
        );
        rig.at(200);
        assert_eq!(rig.bounds("card").y, start.y + 100.0);
        assert!(!rig.ui.is_animating());
    }

    #[test]
    fn offsets_place_the_element_and_animate_when_they_change() {
        let placed = |x: f32| -> Element<Message> {
            below(
                0.0,
                motion(text("Note").name("note"))
                    .offset(x, 5.0)
                    .layout(Transition::millis(200))
                    .into(),
            )
        };
        let mut rig = Rig::new(placed(0.0), 1.0);
        let origin = rig.bounds("note");
        rig.rebuild(placed(10.0));
        let start = rig.bounds("note");
        assert_eq!(
            (start.x, start.y),
            (origin.x, origin.y),
            "starts where it was"
        );
        rig.at(100);
        let middle = rig.bounds("note").x;
        assert!(middle > origin.x && middle < origin.x + 10.0, "{middle}");
        rig.at(200);
        assert_eq!(rig.bounds("note").x, origin.x + 10.0);
        let mut fresh = Rig::new(placed(10.0), 1.0);
        let at_rest = fresh.bounds("note");
        assert_eq!(
            (at_rest.x, at_rest.y),
            (origin.x + 10.0, origin.y),
            "placed at once"
        );
    }

    #[test]
    fn scrolling_moves_content_without_animating_it() {
        let tall = || -> Element<Message> {
            scroll_view(vstack![
                container(text("")).height(500.0),
                motion(text("Deep").name("deep")).layout(Transition::millis(200)),
                container(text("")).height(500.0),
            ])
            .name("list")
        };
        let mut rig = Rig::new(tall(), 1.0);
        let before = rig.bounds("deep");
        assert!(rig.ui.scroll_to(
            "list",
            (None, Some(300.0)),
            &Transition::Instant,
            &mut rig.text
        ));
        assert_eq!(
            rig.bounds("deep").y,
            before.y - 300.0,
            "moves with the content at once"
        );
        rig.at(100);
        assert_eq!(rig.bounds("deep").y, before.y - 300.0, "and stays there");
    }

    #[test]
    fn scroll_requests_animate_and_reach_their_target() {
        let tall = || -> Element<Message> {
            scroll_view(vstack![
                container(text("")).height(600.0),
                text("Target").name("target"),
                container(text("")).height(600.0),
            ])
            .name("list")
        };
        let mut rig = Rig::new(tall(), 1.0);
        let top = rig.bounds("target").y;
        let transition = Transition::millis(200);
        assert!(
            rig.ui
                .scroll_to("list", (None, Some(400.0)), &transition, &mut rig.text)
        );
        rig.at(100);
        let middle = rig.bounds("target").y;
        assert!(middle < top && middle > top - 400.0, "on its way: {middle}");
        rig.at(200);
        rig.at(216);
        assert_eq!(rig.bounds("target").y, top - 400.0);
        // Centering the target scrolls it to the middle of the 300 px window.
        assert!(
            rig.ui
                .scroll_into_view("target", ScrollAlign::Center, &transition, &mut rig.text)
        );
        rig.at(500);
        rig.at(516);
        let centered = rig.bounds("target");
        assert!(
            (centered.y + centered.height / 2.0 - 150.0).abs() <= 1.0,
            "{centered:?}"
        );
    }

    fn board(width: f32) -> Element<Message> {
        below(
            40.0,
            motion(
                container(multiline_text("Drag me while I grow and shrink"))
                    .width(width)
                    .name("note"),
            )
            .layout(Transition::millis(300))
            .draggable()
            .on_drag(|update| Message::Drag(update.phase))
            .into(),
        )
    }

    #[test]
    fn a_dragged_element_follows_the_pointer_while_it_resizes_and_springs_home() {
        let mut rig = Rig::new(board(120.0), 1.0);
        let home = rig.bounds("note");
        let grab = (home.x + 10.0, home.y + 5.0);
        rig.input(Input::PointerMoved {
            x: grab.0,
            y: grab.1,
        });
        rig.input(Input::PointerButton {
            button: PointerButton::Left,
            pressed: true,
        });
        assert_eq!(rig.ui.take_messages(), [Message::Drag(DragPhase::Start)]);
        rig.at(16);
        rig.input(Input::PointerMoved {
            x: grab.0 + 50.0,
            y: grab.1 + 20.0,
        });
        let dragged = rig.bounds("note");
        assert_eq!(
            (dragged.x, dragged.y),
            (home.x + 50.0, home.y + 20.0),
            "exactly"
        );
        // The application widens the note mid-drag; the width animates under the finger.
        rig.rebuild(board(200.0));
        rig.at(166);
        let growing = rig.bounds("note");
        assert!(
            growing.width > 120.0 && growing.width < 200.0,
            "{growing:?}"
        );
        assert_eq!((growing.x, growing.y), (home.x + 50.0, home.y + 20.0));
        // A quick flick right just before letting go.
        for (step, millis) in [(1.0_f32, 174), (2.0, 182), (3.0, 190)] {
            rig.at(millis);
            rig.input(Input::PointerMoved {
                x: grab.0 + 50.0 + 30.0 * step,
                y: grab.1 + 20.0,
            });
        }
        let released = rig.bounds("note").x;
        rig.input(Input::PointerButton {
            button: PointerButton::Left,
            pressed: false,
        });
        let phases: Vec<_> = rig.ui.take_messages();
        assert!(
            phases.contains(&Message::Drag(DragPhase::End)),
            "{phases:?}"
        );
        rig.at(206);
        assert!(
            rig.bounds("note").x > released,
            "keeps the throw's momentum"
        );
        rig.at(3000);
        rig.at(3016);
        let rest = rig.bounds("note");
        assert_eq!(
            (rest.x, rest.y, rest.width),
            (home.x, home.y, 200.0),
            "home, grown"
        );
        assert!(!rig.ui.is_animating());
    }

    #[test]
    fn the_pointer_grabs_the_element_where_it_shows() {
        let placed = || -> Element<Message> {
            below(
                0.0,
                motion(
                    container(text("Note"))
                        .width(60.0)
                        .height(30.0)
                        .name("note"),
                )
                .offset(200.0, 100.0)
                .draggable()
                .on_drag(|update| Message::Drag(update.phase))
                .into(),
            )
        };
        let mut rig = Rig::new(placed(), 1.0);
        let note = rig.bounds("note");
        // Where layout put the note before its offset, nothing shows and nothing grabs.
        rig.input(Input::PointerMoved {
            x: note.x - 200.0 + 5.0,
            y: note.y - 100.0 + 5.0,
        });
        assert_eq!(rig.ui.cursor(), crate::Cursor::Default);
        rig.input(Input::PointerMoved {
            x: note.x + 5.0,
            y: note.y + 5.0,
        });
        assert_eq!(rig.ui.cursor(), crate::Cursor::Grab);
        rig.input(Input::PointerButton {
            button: PointerButton::Left,
            pressed: true,
        });
        assert_eq!(rig.ui.take_messages(), [Message::Drag(DragPhase::Start)]);
    }

    fn rows(hidden: bool) -> Element<Message> {
        vstack![
            motion(container(text("First")).height(40.0))
                .hidden(hidden)
                .collapse()
                .on_hidden(|| Message::Hidden),
            text("Second").name("second"),
        ]
        .into()
    }

    #[test]
    fn hiding_fades_collapses_and_reports_once() {
        let mut rig = Rig::new(rows(false), 1.0);
        let shown = rig.bounds("second").y;
        rig.rebuild(rows(true));
        rig.at(125);
        let middle = rig.bounds("second").y;
        assert!(
            middle < shown && middle > shown - 40.0,
            "closing the gap: {middle}"
        );
        assert_eq!(rig.ui.take_messages(), Vec::<Message>::new());
        rig.at(250);
        rig.at(266);
        assert!(rig.bounds("second").y <= shown - 40.0 + 0.01);
        assert_eq!(rig.ui.take_messages(), [Message::Hidden]);
        rig.at(400);
        assert_eq!(
            rig.ui.take_messages(),
            Vec::<Message>::new(),
            "reported once"
        );
    }

    #[test]
    fn entrances_fade_in_and_reduced_motion_skips_them() {
        let view = || -> Element<Message> {
            motion(text("Hello"))
                .enter(Enter::fade(Transition::millis(200)))
                .name("hello")
        };
        let mut rig = Rig::new(view(), 1.0);
        assert_eq!(rig.painted_opacity("hello"), 0.0);
        rig.at(100);
        let middle = rig.painted_opacity("hello");
        assert!(middle > 0.0 && middle < 1.0, "{middle}");
        rig.at(200);
        rig.at(216);
        assert_eq!(rig.painted_opacity("hello"), 1.0);

        let mut calm = Rig::new(text("").into(), 1.0);
        calm.ui.set_reduce_motion(true);
        calm.rebuild(view());
        assert_eq!(calm.painted_opacity("hello"), 1.0);
        assert!(!calm.ui.is_animating());
    }

    #[test]
    fn drag_motion_defers_arrange_until_layout() {
        use std::{cell::Cell, rc::Rc};

        struct Probe {
            arranges: Rc<Cell<u32>>,
        }

        impl Widget<Message> for Probe {
            fn measure(&mut self, _: &mut LayoutCx<'_>, _: Size) -> Size {
                Size::new(60.0, 30.0)
            }

            fn arrange(&mut self, _: &mut LayoutCx<'_>, _: Bounds) {
                self.arranges.set(self.arranges.get() + 1);
            }

            fn paint(&self, _: &mut PaintCx<'_>) {}
        }

        let arranges = Rc::new(Cell::new(0));
        let root = below(
            0.0,
            motion(
                Element::new(Probe {
                    arranges: Rc::clone(&arranges),
                })
                .name("card"),
            )
            .draggable()
            .into(),
        );
        let mut rig = Rig::new(root, 1.0);
        let start = rig.bounds("card");
        rig.input(Input::PointerMoved {
            x: start.x + 10.0,
            y: start.y + 10.0,
        });
        rig.input(Input::PointerButton {
            button: PointerButton::Left,
            pressed: true,
        });
        rig.ui.layout(&mut rig.text);
        let before = arranges.get();

        // Several PointerMoved events during a drag queue arrange without running it each time.
        for step in 1_u16..=10 {
            rig.ui.input_at(
                Input::PointerMoved {
                    x: start.x + 10.0 + f32::from(step) * 5.0,
                    y: start.y + 10.0,
                },
                rig.now,
                &mut rig.text,
            );
        }
        assert_eq!(
            arranges.get(),
            before,
            "drag motion should wait for the frame's layout pass"
        );

        // One layout applies the latest drag offset.
        rig.ui.layout(&mut rig.text);
        assert_eq!(arranges.get(), before + 1);
        assert!((rig.bounds("card").x - (start.x + 50.0)).abs() < 0.01);
    }

    #[test]
    fn reordering_collapsing_rows_does_not_clip_their_layout_animation() {
        use crate::widgets::{Align, button};
        use thornyui::{Rgba, Scene, anim::Easing, rgba, software};

        let red = rgba(0xe040_40ff);
        let green = rgba(0x40b0_60ff);
        let blue = rgba(0x4060_e0ff);
        let linear = Transition::timed(Duration::from_millis(200), Easing::Identity);
        let list = |order: &[(u32, Rgba)]| -> Element<Message> {
            let items = order.iter().map(|&(id, color)| {
                motion(
                    container(
                        button("Hit")
                            .on_press(Message::Hidden)
                            .name(format!("btn-{id}")),
                    )
                    .align_x(Align::Start)
                    .width(200.0)
                    .height(40.0)
                    .background(color)
                    .name(format!("row-{id}")),
                )
                .layout(linear.clone())
                .collapse()
                .name(format!("slot-{id}"))
                .key(id)
            });
            crate::widgets::vstack(items).spacing(0.0).into()
        };

        let mut rig = Rig::new(list(&[(0, red), (1, green), (2, blue)]), 1.0);
        // Move row 0 from slot 0 (y=0..40) to slot 2 (y=80..120).
        rig.rebuild(list(&[(1, green), (2, blue), (0, red)]));
        rig.at(100);

        let slot0 = rig.bounds("slot-0");
        let row0 = rig.bounds("row-0");
        assert!(
            row0.bottom() <= slot0.y && (row0.y - 40.0).abs() < 1.0,
            "row 0 should be mid-flight at y≈40, outside its destination slot: row={row0:?}, slot={slot0:?}"
        );
        assert_eq!(
            rig.ui.visible_bounds("row-0"),
            Some(row0),
            "visible_bounds must not clip a shown collapsing row to its destination slot"
        );

        let mut scene = Scene::new(1.0);
        rig.ui.paint(&mut scene, &mut rig.text);
        let frame = software::render(&scene, 400, 300, Rgba::TRANSPARENT).expect("valid frame");
        // Row 0 is last in tree order, so it paints on top at its gliding position (y≈40..80).
        assert_eq!(
            frame.pixel(180, 60),
            Some([0xe0, 0x40, 0x40, 0xff]),
            "row 0 should paint unclipped while gliding outside its destination slot"
        );

        // Hit-testing should also reach row 0's button where it is drawn, not only inside its slot.
        let btn = rig.bounds("btn-0");
        rig.input(Input::PointerMoved {
            x: btn.x + 5.0,
            y: btn.y + 5.0,
        });
        rig.input(Input::PointerButton {
            button: PointerButton::Left,
            pressed: true,
        });
        rig.input(Input::PointerButton {
            button: PointerButton::Left,
            pressed: false,
        });
        assert_eq!(rig.ui.take_messages(), [Message::Hidden]);
    }

    #[test]
    fn collapsing_clips_only_along_collapse_axis_and_leaves_cross_axis_exit_unclipped() {
        use thornyui::{Rgba, Scene, anim::Easing, rgba, software};

        let fill = rgba(0xd050_50ff);
        let linear = Transition::timed(Duration::from_millis(200), Easing::Identity);
        let view = |hidden: bool| -> Element<Message> {
            vstack![
                motion(
                    container(text(""))
                        .width(100.0)
                        .height(40.0)
                        .background(fill)
                        .name("bar"),
                )
                .hidden(hidden)
                .exit(Pose {
                    x: 60.0,
                    y: 0.0,
                    opacity: 1.0,
                })
                .presence(linear.clone())
                .collapse()
                .name("motion"),
                text("Below").name("below"),
            ]
            .into()
        };

        let mut rig = Rig::new(view(false), 1.0);
        rig.rebuild(view(true));
        rig.at(100);

        let slot = rig.bounds("motion");
        assert!(
            (slot.height - 20.0).abs() < 0.5,
            "halfway collapsed: {slot:?}"
        );
        let mut scene = Scene::new(1.0);
        rig.ui.paint(&mut scene, &mut rig.text);
        let frame = software::render(&scene, 400, 300, Rgba::TRANSPARENT).expect("valid frame");

        // Inside the shrinking height and shifted right by +30 px (past original 100 px width): painted.
        assert_eq!(
            frame.pixel(115, 10),
            Some([0xd0, 0x50, 0x50, 0xff]),
            "horizontal exit pose must not be clipped by a vertical collapse"
        );
        // Below the shrinking height (where the uncollapsed 40 px child extends): clipped away.
        assert_eq!(
            frame.pixel(115, 25),
            Some([0, 0, 0, 0]),
            "vertical collapse must clip content extending past the shrinking slot"
        );
    }

    #[test]
    fn list_view_paints_motion_item_gliding_through_viewport_from_offscreen_slot() {
        use crate::widgets::list_view;
        use thornyui::{Rgba, Scene, anim::Easing, rgba, software};

        let red = rgba(0xe040_40ff);
        let gray = rgba(0x3030_30ff);
        let linear = Transition::timed(Duration::from_millis(200), Easing::Identity);
        let view = |order: &[(u32, Rgba)]| -> Element<Message> {
            let items = order.iter().map(|&(id, color)| {
                motion(
                    container(text(""))
                        .height(40.0)
                        .background(color)
                        .name(format!("item-{id}")),
                )
                .layout(linear.clone())
                .name(format!("slot-{id}"))
                .key(id)
            });
            list_view(items).spacing(0.0).height(80.0).into()
        };

        let mut rig = Rig::new(view(&[(0, red), (1, gray), (2, gray), (3, gray)]), 1.0);
        // Move item 0 from y=0..40 (in viewport) to y=120..160 (outside the 80 px viewport).
        rig.rebuild(view(&[(1, gray), (2, gray), (3, gray), (0, red)]));
        rig.at(40);

        let slot0 = rig.bounds("slot-0");
        let item0 = rig.bounds("item-0");
        assert!(
            slot0.y >= 80.0 && (item0.y - 24.0).abs() < 1.0,
            "item 0 slot should be offscreen while its animated child is at y≈24: slot={slot0:?}, item={item0:?}"
        );
        let mut scene = Scene::new(1.0);
        rig.ui.paint(&mut scene, &mut rig.text);
        let frame = software::render(&scene, 400, 300, Rgba::TRANSPARENT).expect("valid frame");
        assert_eq!(
            frame.pixel(50, 44),
            Some([0xe0, 0x40, 0x40, 0xff]),
            "ListView must not cull a Motion item whose animated reach is inside the viewport"
        );
    }

    #[test]
    fn on_hidden_fires_with_reduced_motion_and_instant_presence() {
        let mut rig = Rig::new(rows(false), 1.0);
        rig.ui.set_reduce_motion(true);
        rig.rebuild(rows(true));
        rig.at(16);
        assert_eq!(rig.ui.take_messages(), [Message::Hidden]);
        rig.at(32);
        assert_eq!(rig.ui.take_messages(), Vec::<Message>::new());
        assert!(!rig.ui.is_animating());

        // Instant presence without reduced motion also reports once.
        let instant = |hidden: bool| -> Element<Message> {
            motion(text("Gone"))
                .hidden(hidden)
                .presence(Transition::Instant)
                .on_hidden(|| Message::Hidden)
                .into()
        };
        let mut rig = Rig::new(instant(false), 1.0);
        rig.rebuild(instant(true));
        rig.at(16);
        assert_eq!(rig.ui.take_messages(), [Message::Hidden]);
        rig.at(32);
        assert!(!rig.ui.is_animating());
    }

    #[test]
    fn reduced_motion_mid_entrance_snaps_appear() {
        let view = || -> Element<Message> {
            motion(text("Hello"))
                .enter(Enter::fade(Transition::millis(200)))
                .name("hello")
        };
        let mut rig = Rig::new(view(), 1.0);
        rig.at(50);
        assert!(rig.painted_opacity("hello") < 0.9);
        rig.ui.set_reduce_motion(true);
        rig.at(66);
        assert_eq!(rig.painted_opacity("hello"), 1.0);
        assert!(!rig.ui.is_animating());
    }
}
