//! Per-widget state that survives rebuilds, keyed by identity and type.
use super::WidgetId;
use std::{
    any::{Any, TypeId},
    collections::{HashMap, HashSet},
};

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
