//! Walks over the tree of [`Node`]s: identity, hit testing, search and focus order.
use super::{
    WidgetId,
    element::{Mapper, Node},
    state::{StateView, States},
};
use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
};
use thornyui::Bounds;

/// What mounting a tree found.
#[derive(Default)]
pub(crate) struct Mounted {
    /// Every identity in the tree.
    pub(crate) seen: HashSet<WidgetId>,
    /// The identities of focusable widgets that are not inert.
    pub(crate) focusable: HashSet<WidgetId>,
    /// How many elements shared an identity with an earlier one.
    pub(crate) duplicates: usize,
}

/// Gives `node` and its descendants their identities: a hash of the parent's identity, the
/// key or position among siblings, and the widget's kind.
///
/// Two siblings with the same key (or a hash collision) would share identity and with it their
/// state. The second one gets an identity derived from its position as well, and the clash is
/// counted so the caller can warn about it.
pub(crate) fn mount(
    node: &mut Node,
    parent: u64,
    index: usize,
    inert: bool,
    states: &States,
    out: &mut Mounted,
) {
    let mut hasher = DefaultHasher::new();
    parent.hash(&mut hasher);
    match node.key {
        Some(key) => (1_u8, key).hash(&mut hasher),
        None => (0_u8, index).hash(&mut hasher),
    }
    node.widget.kind().hash(&mut hasher);
    let mut id = hasher.finish();
    if out.seen.contains(&WidgetId(id)) {
        out.duplicates += 1;
        let mut salt = 0_u64;
        while out.seen.contains(&WidgetId(id)) {
            let mut hasher = DefaultHasher::new();
            (id, index, salt).hash(&mut hasher);
            id = hasher.finish();
            salt += 1;
        }
    }
    node.id = WidgetId(id);
    out.seen.insert(node.id);
    node.widget.mount(StateView::new(states, node.id));
    if node.widget.focusable() && !inert {
        out.focusable.insert(node.id);
    }
    let first_live = node.widget.inert_children();
    for child_index in 0..node.widget.child_count() {
        if let Some(child) = node.widget.child_mut(child_index) {
            mount(
                child,
                id,
                child_index,
                inert || child_index < first_live,
                states,
                out,
            );
        }
    }
}

/// Clears every remembered measurement under `node`.
pub(crate) fn forget_measurements(node: &mut Node) {
    node.measured.clear();
    for index in 0..node.widget.child_count() {
        if let Some(child) = node.widget.child_mut(index) {
            forget_measurements(child);
        }
    }
}

/// Clears the remembered measurements of `id` and its ancestors under `node`, so the next
/// layout measures them again while the rest of the tree keeps its measurements. Returns
/// whether `id` is under `node`.
pub(crate) fn forget_path(node: &mut Node, id: WidgetId) -> bool {
    if node.id == id {
        node.measured.clear();
        return true;
    }
    for index in 0..node.widget.child_count() {
        if let Some(child) = node.widget.child_mut(index)
            && forget_path(child, id)
        {
            node.measured.clear();
            return true;
        }
    }
    false
}

/// Recomputes the reach of `id`'s ancestors under `node` after `id` was arranged again by
/// itself. Returns whether `id` is under `node`.
pub(crate) fn refresh_reach(node: &mut Node, id: WidgetId) -> bool {
    if node.id == id {
        return true;
    }
    for index in 0..node.widget.child_count() {
        if let Some(child) = node.widget.child_mut(index)
            && refresh_reach(child, id)
        {
            node.refresh_reach();
            return true;
        }
    }
    false
}

/// The live children of `node`, topmost first: inert children under a modal layer are left
/// out.
fn live_children_rev(node: &Node) -> impl Iterator<Item = &Node> {
    let first_live = node.widget.inert_children();
    (first_live..node.widget.child_count())
        .rev()
        .filter_map(|index| node.widget.child(index))
}

/// The interactive widget at `(x, y)`, topmost first.
///
/// A descendant that an animation moved out of its parent's bounds still takes the pointer
/// where it shows, unless an ancestor clips it.
pub(crate) fn hit(node: &Node, x: f32, y: f32, states: &States) -> Option<WidgetId> {
    if !node.reach.contains(x, y) {
        return None;
    }
    let inside = node.widget.hit_bounds(node.bounds).contains(x, y);
    if inside
        && node
            .widget
            .captures_pointer_at(node.bounds, x, y, StateView::new(states, node.id))
    {
        return Some(node.id);
    }
    let in_clip = node
        .widget
        .clip_bounds(node.bounds)
        .is_none_or(|clip| clip.contains(x, y));
    if in_clip
        && let Some(target) = live_children_rev(node).find_map(|child| hit(child, x, y, states))
    {
        return Some(target);
    }
    (inside && node.widget.interactive()).then_some(node.id)
}

/// Pushes the identities of the elements at `(x, y)`, from `node` down to the topmost leaf.
pub(crate) fn hit_path(node: &Node, x: f32, y: f32, path: &mut Vec<WidgetId>) -> bool {
    if !node.reach.contains(x, y) {
        return false;
    }
    path.push(node.id);
    let mut found = node.widget.hit_bounds(node.bounds).contains(x, y);
    if node
        .widget
        .clip_bounds(node.bounds)
        .is_none_or(|clip| clip.contains(x, y))
    {
        for child in live_children_rev(node) {
            if hit_path(child, x, y, path) {
                found = true;
                break;
            }
        }
    }
    if !found {
        path.pop();
    }
    found
}

pub(crate) fn find(node: &Node, id: WidgetId) -> Option<&Node> {
    if node.id == id {
        return Some(node);
    }
    node.children().find_map(|child| find(child, id))
}

pub(crate) fn find_mut(node: &mut Node, id: WidgetId) -> Option<&mut Node> {
    if node.id == id {
        return Some(node);
    }
    let index = (0..node.widget.child_count()).find(|&index| {
        node.widget
            .child(index)
            .is_some_and(|c| find(c, id).is_some())
    })?;
    find_mut(node.widget.child_mut(index)?, id)
}

/// The node at the end of `path`, which starts at `node`, and the message mappers of every
/// node along the way, outermost first.
pub(crate) fn follow_mut<'a>(
    node: &'a mut Node,
    path: &[WidgetId],
    mappers: &mut Vec<Mapper>,
) -> Option<&'a mut Node> {
    let (&first, rest) = path.split_first()?;
    if node.id != first {
        return None;
    }
    if let Some(mapper) = &node.mapper {
        mappers.push(mapper.clone());
    }
    let Some(&next) = rest.first() else {
        return Some(node);
    };
    let index = (0..node.widget.child_count())
        .find(|&index| node.widget.child(index).is_some_and(|c| c.id == next))?;
    follow_mut(node.widget.child_mut(index)?, rest, mappers)
}

/// The node `id` and the clip its ancestors put it in.
pub(crate) fn find_with_clip(node: &Node, id: WidgetId, clip: Bounds) -> Option<(&Node, Bounds)> {
    if node.id == id {
        return Some((node, clip));
    }
    let child_clip = match node.widget.clip_bounds(node.bounds) {
        Some(bounds) => clip.intersect(bounds),
        None => clip,
    };
    node.children()
        .find_map(|child| find_with_clip(child, id, child_clip))
}

/// Pushes the identities from `node` down to `id` onto `path`, both included. Returns whether
/// `id` is in the subtree; `path` is left as it was if not.
pub(crate) fn path_to(node: &Node, id: WidgetId, path: &mut Vec<WidgetId>) -> bool {
    path.push(node.id);
    if node.id == id || node.children().any(|child| path_to(child, id, path)) {
        return true;
    }
    path.pop();
    false
}

/// The Tab stops under `node` in tree order, skipping inert subtrees.
pub(crate) fn focus_order(node: &Node, order: &mut Vec<WidgetId>) {
    if node.widget.tab_stop() {
        order.push(node.id);
    }
    let first_live = node.widget.inert_children();
    for index in first_live..node.widget.child_count() {
        if let Some(child) = node.widget.child(index) {
            focus_order(child, order);
        }
    }
}

/// Calls `f` on `node` and every descendant in tree order.
pub(crate) fn visit<'a>(node: &'a Node, f: &mut impl FnMut(&'a Node)) {
    f(node);
    for child in node.children() {
        visit(child, f);
    }
}

/// The first element named `name` under `node`.
pub(crate) fn find_named<'a>(node: &'a Node, name: &str) -> Option<&'a Node> {
    if node.name.as_deref() == Some(name) {
        return Some(node);
    }
    node.children().find_map(|child| find_named(child, name))
}
