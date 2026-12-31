// The observations a realm owes at its next rendering update (HTML "update the rendering": "update intersection
// observations", "gather active resize observations") — a word of its generations each (`GEN_OBSERVATIONS`, a bit a
// kind), which keeps its event loop stepping (timers.rs `rendering_requested`) until the update runs them; and beside it
// the kinds it has observers of at all (`GEN_OBSERVERS`), which a change asks to be owed only where it has some — both
// read by its bindings with no call before they ask the engine anything (generations.js `observationsAskable`).
//
// Owed by whatever can move what they observe: an `observe()` (its first notification is owed whatever the geometry),
// a scroll (`INTERSECTION`, `POST_LAYOUT`, `CONTENT_VISIBILITY`, `TIMELINES`), a DOM mutation or a viewport change (all) — each
// here and in the realms whose observers observe a node of this one's, or through it (foreign_observations.rs); and by an
// intersection observer's delay running out. The update runs a kind's only where it is owed or the layout moved since it last did
// (`due`).
//
// (…and of kinds of their own, the `<object>`s and `<embed>`s that wait to be rendered, plugins.rs, what the update says of
// the layout until the next — the boxes anchors place, anchors.rs, the scroll states containers are asked for, scroll_state.rs,
// and where scrolled boxes and those that snap stand, walk_ops.rs `settle_scrolls` — and what is under the mouse pointer once
// what was there is out of the document or a look at it is asked for, pointer.rs `owe_look`, and how near the viewport the
// boxes are that skip their contents away from it, content_visibility.rs, and where scroll-driven animations' timelines are,
// scroll_timelines.rs)

use crate::dom::{realm_id, RealmState, GEN_OBSERVATIONS, GEN_OBSERVERS};

// The kinds, a bit each.
pub(crate) const INTERSECTION: u32 = 1;
pub(crate) const RESIZE: u32 = 2;
pub(crate) const PLUGINS: u32 = 4;
pub(crate) const POST_LAYOUT: u32 = 8;
pub(crate) const POINTED: u32 = 16;
pub(crate) const CONTENT_VISIBILITY: u32 = 32;
pub(crate) const TIMELINES: u32 = 64;
const ALL: u32 = INTERSECTION | RESIZE | PLUGINS | POST_LAYOUT | POINTED | CONTENT_VISIBILITY | TIMELINES;

impl RealmState {
    // The kinds this realm has observers observing anything of, told to its bindings (`GEN_OBSERVERS`) — what a
    // change asks of it — and those no more held no more owed: with nothing to deliver, no update would clear them, and
    // they would keep the event loop stepping.
    pub(crate) fn note_observers(&self) {
        let kinds = u32::from(self.intersection_observers.observing()) * INTERSECTION
            | u32::from(self.resize_observers.observing()) * RESIZE
            | u32::from(!self.waiting_plugins.is_empty()) * PLUGINS
            | u32::from(self.anchors.has_styled() || self.scroll_states.asked() || self.settles_scrollers()) * POST_LAYOUT
            | u32::from(self.look_asked || self.pointed.is_some() && self.hover_lost) * POINTED
            | u32::from(self.content_visibility.any()) * CONTENT_VISIBILITY
            | u32::from(self.follows_scrolls.get()) * TIMELINES;
        self.generations.set(GEN_OBSERVERS, kinds);
        let owed = self.generations.get(GEN_OBSERVATIONS);
        if owed & !kinds != 0 {
            self.generations.set(GEN_OBSERVATIONS, owed & kinds);
        }
    }
    // Whether a rendering update may move a scroller by its layout, or by where the page is scrolled to: one is scrolled, which
    // the layout clamps and anchors, or snaps.
    pub(crate) fn settles_scrollers(&self) -> bool {
        !self.scrolled_nodes.is_empty() || self.snap_styled.get()
    }
    // `kinds` owed, of those this realm has observers of: whether any was not owed before.
    pub(crate) fn owe_observations(&self, kinds: u32) -> bool {
        let owed = self.generations.get(GEN_OBSERVATIONS);
        let raised = kinds & self.generations.get(GEN_OBSERVERS) & !owed;
        if raised != 0 {
            self.generations.set(GEN_OBSERVATIONS, owed | raised);
        }
        raised != 0
    }
}

// Realm `cid`'s document as it is shown until the next rendering update, or the next move a user makes of it: HTML's "run
// snapshot post-layout state steps" — and its scrollers settled where that layout has them, whose scroll events are the next
// update's.
pub(crate) fn show_post_layout(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    crate::anchors::show(scope, cid);
    crate::scroll_state::show(scope, cid);
    if crate::dom::realm(scope, cid).settles_scrollers() && crate::walk_ops::update_scrolls(scope, cid).is_ok() {
        crate::walk_ops::settle_waiting(scope, cid, None);
    }
    ran(crate::dom::realm(scope, cid), POST_LAYOUT);
}
// __dom.showPostLayout() — …the calling realm's.
fn show_post_layout_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    show_post_layout(scope, cid);
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "showPostLayout", show_post_layout_op);
    crate::dom::register(scope, ns, "observationsChanged", observations_changed);
}

// Whether realm `cid`'s update of `kind` has anything to run — it has observers of it, and it is owed or the layout moved
// since that update last ran (`last`, the generation it ran on, which it takes) — owed no more either way: one owed while
// the generation is read (the sheets handed, the restyles marked) is this update's.
pub(crate) fn due(scope: &mut v8::PinScope<'_, '_>, cid: i32, kind: u32, last: impl FnOnce(&mut RealmState) -> &mut Option<u32>) -> bool {
    let observing = crate::dom::realm(scope, cid).generations.get(GEN_OBSERVERS) & kind != 0;
    let generation = if observing { crate::walk_ops::geometry_generation(scope, cid).ok() } else { None };
    let st = &mut **crate::dom::realm(scope, cid);
    let owed = st.generations.get(GEN_OBSERVATIONS);
    ran(st, kind);
    let Some(generation) = generation else { return false };
    let last = last(st);
    if owed & kind == 0 && *last == Some(generation) {
        return false;
    }
    *last = Some(generation);
    true
}

// …an update of `kind` run in the realm: owed no more.
pub(crate) fn ran(st: &RealmState, kind: u32) {
    st.generations.set(GEN_OBSERVATIONS, st.generations.get(GEN_OBSERVATIONS) & !kind);
}

// …kinds owed in the calling realm, the event loop woken where one was not owed before.
pub(crate) fn owe(scope: &mut v8::PinScope<'_, '_>, cid: i32, kinds: u32) {
    if crate::dom::dom(scope).arena.realm_state(cid).is_some_and(|st| st.owe_observations(kinds)) {
        crate::timers::wake(scope);
    }
}

// …realm `cid`'s scrolling: the intersection observations owed, by it and by each realm that observes another realm's node
// or through its viewport.
pub(crate) fn scrolled(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    owe(scope, cid, INTERSECTION | POST_LAYOUT | CONTENT_VISIBILITY | TIMELINES);
    owe_foreign(scope);
}
// …what each realm observes of another's by the viewport.
pub(crate) fn owe_foreign(scope: &mut v8::PinScope<'_, '_>) {
    for realm in crate::dom::dom(scope).arena.foreign_viewport_observers() {
        owe(scope, realm, INTERSECTION | CONTENT_VISIBILITY | TIMELINES);
    }
}

// __dom.observationsChanged() — something any kind observes may have moved (a DOM mutation, a viewport change): all
// owed by the calling realm, and by each realm whose observers observe another realm's node that was not asked since its
// update last ran (foreign_observations.rs), asked now — the event loop woken where any was not owed before.
fn observations_changed(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    changed(scope, cid);
}
pub(crate) fn changed(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let arena = &mut crate::dom::dom(scope).arena;
    let mut raised = arena.realm_state(cid).is_some_and(|st| st.owe_observations(ALL));
    for realm in arena.foreign_observers_to_ask(cid) {
        raised |= arena.realm_state(realm).is_some_and(|st| st.owe_observations(ALL));
    }
    if raised {
        crate::timers::wake(scope);
    }
}
