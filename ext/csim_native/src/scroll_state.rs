// CSS Conditional 5's SCROLL STATE queries (§6.3, `@container scroll-state(…)`): what an element of `container-type:
// scroll-state` is by where the page is scrolled to — a sticky box held at an edge (`stuck`), the area its scroll container
// has snapped to (`snapped`), a scroll container with more to scroll to (`scrollable`) or the way it was last scrolled by
// (`scrolled`).
//
// Its contents are styled with what it was as of the last rendering update, as what they are styled with may move it again
// (§6.3.1): "scroll-state query containers update their current state as part of run snapshot post-layout state steps …
// This snapshotted state will be used for any style and layout updates until the next time these steps are run." So a
// container first asked is in no state at all, and the update that is owed then says what it is (`show`).

use std::cell::RefCell;

use rustc_hash::FxHashMap;
use style::stylesheets::container_rule::{ContainerScrollState, ContainerSides};
use style::values::computed::ContainerType;

use crate::dom::{dom, realm, NodeId, RealmArena, RealmState};
use crate::observations::POST_LAYOUT;

#[derive(Default)]
pub(crate) struct ScrollStates {
    // The containers asked, with the state each was in at the last rendering update.
    shown: RefCell<FxHashMap<NodeId, ContainerScrollState>>,
    // The way each box was last scrolled by, in each axis, while it is in the tree.
    pub(crate) scrolled: FxHashMap<NodeId, ContainerSides>,
}

impl ScrollStates {
    pub(crate) fn asked(&self) -> bool {
        !self.shown.borrow().is_empty()
    }
    // Box `id` scrolled by `[dx, dy]` from where it was: a relative scroll, which says nothing of an axis it left alone
    // (Chrome).
    pub(crate) fn scrolled_by(&mut self, id: NodeId, [dx, dy]: [f64; 2]) {
        let ways = [(dx, ContainerSides::X, ContainerSides::LEFT, ContainerSides::RIGHT), (dy, ContainerSides::Y, ContainerSides::TOP, ContainerSides::BOTTOM)];
        for (delta, axis, back, on) in ways.into_iter().filter(|&(delta, ..)| delta != 0.0) {
            let sides = self.scrolled.entry(id).or_default();
            *sides = *sides - axis | if delta < 0.0 { back } else { on };
        }
    }
    pub(crate) fn forget(&mut self, id: NodeId) {
        self.shown.get_mut().remove(&id);
        self.scrolled.remove(&id);
    }
}

// The state the contents of `id` are styled with — asked for the first time, none until the rendering update it owes.
pub(crate) fn shown(st: &RealmState, id: NodeId) -> ContainerScrollState {
    let states = &st.scroll_states;
    if let Some(&state) = states.shown.borrow().get(&id) {
        return state;
    }
    states.shown.borrow_mut().insert(id, ContainerScrollState::default());
    st.note_observers();
    st.owe_observations(POST_LAYOUT);
    ContainerScrollState::default()
}

// Every container of realm `cid`'s document that was asked shown in the state the layout as it is now has it in, the
// contents of one in another styled again (§6.3.1, "run snapshot post-layout state steps").
pub(crate) fn show(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    if !realm(scope, cid).scroll_states.asked() {
        return;
    }
    let asked: Vec<NodeId> = realm(scope, cid).scroll_states.shown.borrow().keys().copied().collect();
    if crate::walk_ops::lay_out_with(scope, cid, crate::content_visibility::Contents::Scrollers(&asked)).is_err() {
        return;
    }
    let d = dom(scope);
    let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
    let mut moved = Vec::new();
    arena.scroll_states.shown.borrow_mut().retain(|&id, was| {
        let style = crate::style::primary_style(arena, id);
        let asked = style.is_some_and(|s| s.get_box().container_type.intersects(ContainerType::SCROLL_STATE));
        let now = if asked { state_of(arena, id) } else { ContainerScrollState::default() };
        if *was != now {
            *was = now;
            moved.push(id);
        }
        asked
    });
    arena.note_observers();
    engine.containers_moved(arena, &moved);
}

// What the last layout and the scroll offsets make of container `id`.
fn state_of(arena: &RealmArena, id: NodeId) -> ContainerScrollState {
    let [snapped_x, snapped_y] = crate::scroll_snap::snapped_to(arena, id);
    let port = crate::scroll_snap::captured_by(arena, id).filter(|_| snapped_x || snapped_y);
    ContainerScrollState {
        stuck: crate::geometry::sticky_delta(arena, id).map_or(ContainerSides::empty(), |[dx, dy]| sides([dx > 0.0, dx < 0.0], [dy > 0.0, dy < 0.0])),
        scrollable: scrollable(arena, id),
        scrolled: scrolled(arena, id),
        snapped_x,
        snapped_y,
        snapped_in_vertical: port.and_then(|p| crate::style::primary_style(arena, p)).is_some_and(|s| s.writing_mode.is_vertical()),
    }
}
fn sides([left, right]: [bool; 2], [top, bottom]: [bool; 2]) -> ContainerSides {
    [(left, ContainerSides::LEFT), (right, ContainerSides::RIGHT), (top, ContainerSides::TOP), (bottom, ContainerSides::BOTTOM)]
        .into_iter()
        .filter_map(|(on, side)| on.then_some(side))
        .collect()
}
// The edges past which `id` has something its user can scroll to (§6.3.4: "scrollable does not match for a hidden
// container, nor for a unreachable scrollable overflow region").
fn scrollable(arena: &RealmArena, id: NodeId) -> ContainerSides {
    let (Some(node), Some(range)) = (arena.get(id), crate::geometry::scroll_range(arena, id)) else { return ContainerSides::empty() };
    let user = crate::scroll_boxes::user_scrolls(arena, id);
    let [x, y] = [0, 1].map(|axis| {
        let ([from, to], at) = (range[axis], node.scroll[axis]);
        [user[axis] && at > from, user[axis] && at < to]
    });
    sides(x, y)
}
// …and the way it was last scrolled by: none where it is no scroll container (§6.3.5).
fn scrolled(arena: &RealmArena, id: NodeId) -> ContainerSides {
    let sides = arena.scroll_states.scrolled.get(&id).copied();
    sides.filter(|_| crate::geometry::has_offset(arena, id)).unwrap_or_default()
}
