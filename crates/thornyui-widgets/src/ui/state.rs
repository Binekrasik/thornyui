//! Per-widget state that survives rebuilds, keyed by identity and type.
use super::WidgetId;
use std::{
    any::{Any, TypeId},
    collections::{HashMap, HashSet},
    time::Instant,
};
use thornyui::anim::{Animatable, Animated, Transition};

/// Every widget's retained state. A widget may keep values of several types; each type has its
/// own slot, so asking for one type never replaces another.
#[derive(Default)]
pub(crate) struct States {
    values: HashMap<(WidgetId, TypeId), Box<dyn Any>>,
}

impl States {
    pub(crate) fn get<T: 'static>(&self, id: WidgetId) -> Option<&T> {
        self.values
            .get(&(id, TypeId::of::<T>()))
            .and_then(|state| state.downcast_ref())
    }

    pub(crate) fn get_or_default<T: Default + 'static>(&mut self, id: WidgetId) -> &mut T {
        self.values
            .entry((id, TypeId::of::<T>()))
            .or_insert_with(|| Box::new(T::default()))
            .downcast_mut()
            .expect("the slot for a type holds a value of that type")
    }

    /// Drops the state of every widget not in `live`.
    pub(crate) fn retain(&mut self, live: &HashSet<WidgetId>) {
        self.values.retain(|(id, _), _| live.contains(id));
    }
}

/// A widget's retained state, read-only, for the [`Widget`](super::Widget) methods that consult
/// it outside event handling.
#[derive(Clone, Copy)]
pub struct StateView<'a> {
    states: &'a States,
    id: WidgetId,
}

impl<'a> StateView<'a> {
    pub(crate) const fn new(states: &'a States, id: WidgetId) -> Self {
        Self { states, id }
    }

    /// The widget's state of type `T`, if it stored one.
    pub fn get<T: 'static>(&self) -> Option<&'a T> {
        self.states.get(self.id)
    }
}

/// Every widget's animated values, keyed by widget, slot name and type: what
/// [`PaintCx::animate`](super::PaintCx::animate) and [`LayoutCx::animate`](super::LayoutCx::animate)
/// keep between frames.
#[derive(Default)]
pub(crate) struct Animations {
    values: HashMap<(WidgetId, &'static str, TypeId), Box<dyn Any>>,
}

impl Animations {
    /// Moves the value in `id`'s `slot` toward `target` and returns it at `now`, with whether it
    /// is still moving. A new slot starts at `from`, or at `target` when there is no `from`.
    #[expect(
        clippy::too_many_arguments,
        reason = "the slot's identity, its target and the frame's clock"
    )]
    pub(crate) fn animate<T: Animatable + 'static>(
        &mut self,
        id: WidgetId,
        slot: &'static str,
        from: Option<T>,
        target: T,
        transition: &Transition,
        now: Instant,
        reduce_motion: bool,
    ) -> (T, bool) {
        let entry = self
            .values
            .entry((id, slot, TypeId::of::<T>()))
            .or_insert_with(|| Box::new(Animated::new(from.unwrap_or(target))));
        let Some(value) = entry.downcast_mut::<Animated<T>>() else {
            return (target, false);
        };
        if reduce_motion {
            value.snap(target);
        } else {
            value.animate_to(target, transition, now);
        }
        let moving = value.settle(now);
        (value.value(now), moving)
    }

    /// Drops the animations of every widget not in `live`.
    pub(crate) fn retain(&mut self, live: &HashSet<WidgetId>) {
        self.values.retain(|(id, _, _), _| live.contains(id));
    }
}
