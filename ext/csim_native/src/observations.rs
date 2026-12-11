// The observations a realm owes at its next rendering update (HTML "update the rendering": "update intersection
// observations", "gather active resize observations") — a word of its generations each (`GEN_OBSERVATIONS`, a bit a
// kind), which keeps its event loop stepping (timers.rs `rendering_requested`) until the update runs them; and beside it
// the kinds it has observers of at all (`GEN_OBSERVERS`), which a change asks to be owed only where it has some — both
// read by its bindings with no call before they ask the engine anything (generations.js `observationsAskable`).
//
// Owed by whatever can move what they observe: an `observe()` (its first notification is owed whatever the geometry),
// a scroll (`INTERSECTION`), a DOM mutation or a viewport change (both, here and in the realms whose observers observe a
// node of this one's: foreign_observations.rs); and by an intersection observer's delay running out. The update runs
// a kind's only where it is owed or the layout moved since it last did (`due`).

use crate::dom::{realm_id, RealmState, GEN_OBSERVATIONS, GEN_OBSERVERS};

// The kinds, a bit each.
pub(crate) const INTERSECTION: u32 = 1;
pub(crate) const RESIZE: u32 = 2;
const BOTH: u32 = INTERSECTION | RESIZE;

impl RealmState {
    // The kinds this realm has observers observing anything of, told to its bindings (`GEN_OBSERVERS`) — what a
    // change asks of it — and those no more held no more owed: with nothing to deliver, no update would clear them, and
    // they would keep the event loop stepping.
    pub(crate) fn note_observers(&self) {
        let kinds = u32::from(self.intersection_observers.observing()) * INTERSECTION | u32::from(self.resize_observers.observing()) * RESIZE;
        self.generations.set(GEN_OBSERVERS, kinds);
        let owed = self.generations.get(GEN_OBSERVATIONS);
        if owed & !kinds != 0 {
            self.generations.set(GEN_OBSERVATIONS, owed & kinds);
        }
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

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "observationsOwed", observations_owed, context_id);
    crate::dom::register(scope, ns, "observationsChanged", observations_changed, context_id);
}

// Whether realm `cid`'s update of `kind` has anything to run — it has observers of it, and it is owed or the layout moved
// since that update last ran (`last`, the generation it ran on, which it takes) — owed no more either way: one owed while
// the generation is read (the sheets handed, the restyles marked) is this update's.
pub(crate) fn due(scope: &mut v8::PinScope<'_, '_>, cid: i32, kind: u32, last: impl FnOnce(&mut RealmState) -> &mut Option<u32>) -> bool {
    let observing = crate::dom::realm(scope, cid).generations.get(GEN_OBSERVERS) & kind != 0;
    let generation = if observing { layout_generation(scope) } else { None };
    let st = &mut **crate::dom::realm(scope, cid);
    let owed = st.generations.get(GEN_OBSERVATIONS);
    st.generations.set(GEN_OBSERVATIONS, owed & !kind);
    let Some(generation) = generation else { return false };
    let last = last(st);
    if owed & kind == 0 && *last == Some(generation) {
        return false;
    }
    *last = Some(generation);
    true
}

// The generation the realm's layout is valid for (the bindings' `layoutGeneration`, layout.js: its sheets handed to the
// style engine and its restyles marked first, as what they change moves it): two reads of the same can see no different
// boxes. None where the realm has no bindings to ask.
pub(crate) fn layout_generation(scope: &mut v8::PinScope<'_, '_>) -> Option<u32> {
    let generation = crate::dom::call_host_step(scope, "layoutGeneration", &[])?;
    generation.uint32_value(scope)
}

// …kinds owed in the calling realm, the event loop woken where one was not owed before.
pub(crate) fn owe(scope: &mut v8::PinScope<'_, '_>, cid: i32, kinds: u32) {
    if crate::dom::realm(scope, cid).owe_observations(kinds) {
        crate::timers::wake(scope);
    }
}

// __dom.observationsOwed(kinds) — `kinds` owed by the calling realm, of those it has observers of: a scroll's, an
// intersection observer's delay run out.
fn observations_owed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let kinds = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope, &args);
    owe(scope, cid, kinds);
}

// __dom.observationsChanged() — something either kind observes may have moved (a DOM mutation, a viewport change): both
// owed by the calling realm, and by each realm whose observers observe another realm's node that was not asked since its
// update last ran (foreign_observations.rs), asked now — the event loop woken where any was not owed before.
fn observations_changed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let arena = &mut crate::dom::dom(scope).arena;
    let mut raised = arena.realm_state(cid).is_some_and(|st| st.owe_observations(BOTH));
    for realm in arena.foreign_observers_to_ask(cid) {
        raised |= arena.realm_state(realm).is_some_and(|st| st.owe_observations(BOTH));
    }
    if raised {
        crate::timers::wake(scope);
    }
}
