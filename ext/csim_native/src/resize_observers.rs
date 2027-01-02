// Resize observers (Resize Observer §3): a realm's ResizeObservers that observe anything, each with its observations —
// the target, the box observed, and the size of it last reported — in creation order, as "gather active observations
// at depth" visits them; which observations each round found active, or skipped; and whether a round left one
// skipped — each gather measuring its targets in the layout of their documents (resize_observation.rs). The observers
// themselves, their callbacks and the entries they are handed are the bindings' (observers.js), which name each by the
// number `roCreate` gave it.

use crate::dom::{nid_arg, realm_id, NodeId, RealmArena};
use crate::observation_list::ObservationList;

// An observation, in its observer's list under the serial it was made with: a target observed again is observed by a
// new one (§3.1 `observe`), which a broadcast of the old one's active entry leaves owing its first report.
struct Observation {
    // The target, held — a root, which the realm's context going lets go of (`discard_resize_observers`).
    held: v8::Global<v8::Value>,
    // Where the observed box's `[inline, block]` sits among the sizes (resize_observation.rs `Sizes`): `BOX_*`.
    box_at: usize,
    // The size of the box last reported — (-1, -1) before the first, which differs from every size, so the first
    // update reports it.
    last: [f64; 2],
}

// One the gather found active: its target, its sizes and depth as the gather measured them, for the entry its
// broadcast makes.
struct Active {
    serial: u64,
    held: v8::Global<v8::Value>,
    sizes: [f64; 10],
    depth: f64,
}

struct Observer {
    id: u32,
    observations: ObservationList<Observation>,
    active: Vec<Active>,
    skipped: bool,
}

#[derive(Default)]
pub(crate) struct ResizeObservers {
    // In creation order: ids only grow, and an observer joins as it first observes something, so it is kept sorted.
    observing: Vec<Observer>,
    next: u32,
    // The layout generation its last update left (observations.rs `due`).
    pub(crate) last_generation: Option<u32>,
}

impl RealmArena {
    // Whether any of realm `cid`'s observations' targets is another realm's node, as its list now stands — a gather
    // finds an adoption since, an unobserve or a disconnect may leave none.
    pub(crate) fn note_resize_foreign(&mut self, cid: i32) {
        let foreign = self.resize_observers.observing.iter().any(|o| o.observations.iter().any(|(_, t, _)| self.get(t).is_some_and(|n| n.realm != cid)));
        self.note_foreign(cid, crate::foreign_observations::RESIZE, foreign);
    }
    // Realm `cid`'s context disposed — a frame removed or navigated: its observations' targets held no more, nor what
    // they reach of its heap (the context with them), as a new context's realm state starts without them.
    pub(crate) fn discard_resize_observers(&mut self, cid: i32) {
        let observers = if cid == self.cur() { Some(&mut self.resize_observers) } else { self.parked_state(cid).map(|s| &mut s.resize_observers) };
        if let Some(observers) = observers {
            observers.observing.clear();
        }
        if let Some(st) = self.realm_state(cid) {
            st.note_observers();
        }
    }
}

impl ResizeObservers {
    // Whether any of them observes anything.
    pub(crate) fn observing(&self) -> bool {
        !self.observing.is_empty()
    }
    fn observer(&mut self, id: u32) -> Option<&mut Observer> {
        self.observing.iter_mut().find(|o| o.id == id)
    }
    // Every observation's target, in the order the gather visits them.
    fn targets(&self) -> Vec<NodeId> {
        self.observing.iter().flat_map(|o| o.observations.iter().map(|(_, t, _)| t)).collect()
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "roCreate", ro_create);
    crate::dom::register(scope, ns, "roObserve", ro_observe);
    crate::dom::register(scope, ns, "roUnobserve", ro_unobserve);
    crate::dom::register(scope, ns, "roDisconnect", ro_disconnect);
    crate::dom::register(scope, ns, "roUpdate", ro_update);
    crate::dom::register(scope, ns, "roTakeActive", ro_take_active);
    crate::dom::register(scope, ns, "roHolds", ro_holds);
}

// __dom.roHolds(id) -> whether the realm holds the observer still: it observes something, or has an observation this
// round found active not yet broadcast.
fn ro_holds(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    rv.set_bool(crate::dom::realm(scope, cid).resize_observers.observer(id).is_some());
}

// __dom.roCreate() -> a new ResizeObserver's number, which orders it among the realm's.
fn ro_create(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let observers = &mut crate::dom::realm(scope, cid).resize_observers;
    let id = observers.next;
    observers.next += 1;
    rv.set_uint32(id);
}

// Where each box `observe()` asks for sits among the sizes: the border box, the content box, the device-pixel content box.
const BOX_BORDER: u32 = 0;
const BOX_CONTENT: u32 = 2;
const BOX_DEVICE_PIXEL_CONTENT: u32 = 4;
// __dom.roObserve(id, targetNid, boxAt, target) — the observer observes the target's box (`boxAt`, its place among the
// sizes), at the end of its list, owed its first report at the next rendering update, whatever the geometry: a target
// observed again by another box of it is observed anew, by the box it is given now. One observed again by the same box is
// observed as it was, the size it last reported kept — where §2.1 `observe` unobserves it first, whose first report would
// be owed again: a callback that observes what it is called for would loop (resize-observer/notify.html test8). Chrome,
// Firefox and Safari alike, and the text to follow them is an open issue (w3c/csswg-drafts#12902).
fn ro_observe(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return };
    let Some(target) = nid_arg(scope, &args, 1) else { return };
    let box_at = match args.get(2).uint32_value(scope).unwrap_or(BOX_BORDER) {
        b @ (BOX_CONTENT | BOX_DEVICE_PIXEL_CONTENT) => b,
        _ => BOX_BORDER,
    } as usize;
    let node = args.get(3);
    if !node.is_object() {
        return;
    }
    let cid = realm_id(scope);
    // (…none by a realm whose context is gone — a frame its own callback removed, observing on: its target would root
    // the context it is in, which nothing lets go of again before the next visit)
    if crate::dom::realm(scope, cid).context_gone(cid) {
        return;
    }
    let held = v8::Global::new(scope, node);
    let arena = crate::dom::realm(scope, cid);
    arena.note_observed(cid, crate::foreign_observations::RESIZE, target);
    let observers = &mut arena.resize_observers;
    if observers.observer(id).and_then(|o| o.observations.get_mut(target)).is_some_and(|ob| ob.box_at == box_at) {
        return;
    }
    if observers.observer(id).is_none() {
        let at = observers.observing.partition_point(|o| o.id < id);
        observers.observing.insert(at, Observer { id, observations: ObservationList::default(), active: Vec::new(), skipped: false });
    }
    let observer = observers.observer(id).expect("inserted above");
    observer.observations.push(target, Observation { held, box_at, last: [-1.0, -1.0] });
    crate::dom::realm(scope, cid).note_observers();
    crate::observations::owe(scope, cid, crate::observations::RESIZE);
}

// __dom.roUnobserve(id, target) -> whether the realm still holds the observer: one left observing nothing is no longer
// the realm's to visit (§3.5: it lives no longer than its references) — once what this round found active of it is
// broadcast, which an unobserve in an earlier callback leaves, as a disconnect does not.
fn ro_unobserve(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return rv.set_bool(false) };
    let target = nid_arg(scope, &args, 1);
    let cid = realm_id(scope);
    let observers = &mut crate::dom::realm(scope, cid).resize_observers;
    let Some(observer) = observers.observer(id) else { return rv.set_bool(false) };
    if let Some(target) = target {
        observer.observations.remove(target);
    }
    let held = !observer.observations.is_empty() || !observer.active.is_empty();
    if !held {
        observers.observing.retain(|o| o.id != id);
    }
    let arena = crate::dom::realm(scope, cid);
    arena.note_resize_foreign(cid);
    arena.note_observers();
    rv.set_bool(held);
}

// __dom.roDisconnect(id) — the observer observes nothing, and what this round found active of it is not broadcast.
fn ro_disconnect(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    arena.resize_observers.observing.retain(|o| o.id != id);
    arena.note_resize_foreign(cid);
    arena.note_observers();
}

// __dom.roUpdate() — the rendering update's resize observation loop (Resize Observer §3.4.1, HTML "update the
// rendering"), where it has any to run (observations.rs `due`: it observes anything, and they are owed or the layout
// moved since): the observations gathered at depth 0 (`gather`), and while any is active, each observer's broadcast —
// the bindings' `broadcastResizeObservations` (observers.js), their callbacks, which answers the shallowest depth it
// broadcast — and those gathered again below it. One left skipped is the loop error, reported — and still active: one
// more update owed, which reports it.
fn ro_update(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    // (…this realm's update run: a change in a realm it observes a node of asks it again)
    crate::dom::dom(scope).arena.foreign_observations_ran(cid);
    if !crate::observations::due(scope, cid, crate::observations::RESIZE, |st| &mut st.resize_observers.last_generation) {
        return;
    }
    let mut active = gather(scope, cid, 0.0);
    while !active.is_empty() {
        let ids: Vec<v8::Local<v8::Value>> = active.iter().map(|&id| v8::Integer::new_from_unsigned(scope, id).into()).collect();
        let ids = v8::Array::new_with_elements(scope, &ids).into();
        // (…none where the broadcast threw, which it does only as a script is terminated)
        let Some(depth) = crate::dom::call_host_step(scope, "broadcastResizeObservations", &[ids]).and_then(|d| d.number_value(scope)) else { return };
        active = gather(scope, cid, depth);
    }
    if crate::dom::realm(scope, cid).resize_observers.observing.iter().any(|o| o.skipped) {
        crate::dom::call_host_step(scope, "resizeObservationsUndelivered", &[]);
        crate::observations::owe(scope, cid, crate::observations::RESIZE);
    }
    // (…the generation the layout its callbacks left is valid for)
    let generation = crate::walk_ops::geometry_generation(scope, cid).ok();
    crate::dom::realm(scope, cid).resize_observers.last_generation = generation;
}

// "Gather active observations at depth" `depth`: each observation whose box's size differs from the one it last
// reported — every target measured (`measure`) — active where its target is deeper than `depth`, else skipped; the
// observers with any active, in creation order, for the broadcast to visit.
fn gather(scope: &mut v8::PinScope<'_, '_>, cid: i32, depth: f64) -> Vec<u32> {
    let measured = measure(scope, cid);
    let observers = &mut crate::dom::realm(scope, cid).resize_observers;
    let mut at = 0;
    let mut with_active = Vec::new();
    for observer in &mut observers.observing {
        observer.active.clear();
        observer.skipped = false;
        for (serial, _, ob) in observer.observations.iter() {
            let Some(&measure) = measured.get(at) else { break };
            at += 1;
            let Some((sizes, d)) = measure else { continue };
            if sizes[ob.box_at] == ob.last[0] && sizes[ob.box_at + 1] == ob.last[1] {
                continue;
            }
            if d > depth {
                observer.active.push(Active { serial, held: ob.held.clone(), sizes, depth: d });
            } else {
                observer.skipped = true;
            }
        }
        if !observer.active.is_empty() {
            with_active.push(observer.id);
        }
    }
    // (…and whether any target is another realm's node, whose changes its realm's then ask this one's update for)
    crate::dom::realm(scope, cid).note_resize_foreign(cid);
    with_active
}
// Every observation's target measured, in the order the gather visits them, in the layout of its document — each realm
// laid out first (`geometry::lay_out_realms_of`: a frame's target is its document's): its sizes at its document's
// device pixel ratio (viewport.rs `pixel_ratio`; all 0 for one not laid out) and its depth (resize_observation.rs) — none for
// one in skipped contents, whose size is as it was until they are shown (CSS Contain 2 §4; Chrome, Firefox).
fn measure(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Vec<Option<([f64; 10], f64)>> {
    let targets = crate::dom::realm(scope, cid).resize_observers.targets();
    crate::geometry::lay_out_realms_of(scope, cid, &targets);
    // (…the targets as they stand once the layouts ran, whose bindings' steps the gather pairs them with by place)
    let targets = crate::dom::realm(scope, cid).resize_observers.targets();
    let kept = crate::clip_path::Clips::default();
    targets
        .into_iter()
        .map(|t| {
            let Some(realm) = crate::dom::dom(scope).arena.get(t).map(|n| n.realm) else { return Some(([0.0; 10], 0.0)) };
            if crate::dom::realm(scope, realm).in_skipped_contents(t, &kept) {
                return None;
            }
            let ratio = crate::viewport::pixel_ratio(scope, realm);
            let svg = crate::dom::dom(scope).arena.get(t).is_some_and(crate::svg_geometry::is_svg);
            // (…an SVG element's box in a `<defs>` one too, as `checkVisibility()` has it: Chrome and Firefox)
            let mut rendered = |honour_skips| crate::rendered::rendered_in(scope, realm, t, true, honour_skips) == Some(true);
            let laid_out = rendered(false) || svg && rendered(true);
            // (…the style engine at hand for a `<use>`'s, whose instance it styles)
            let sizes = match laid_out {
                true if svg => {
                    crate::rendered::measured_in(scope, realm, &Default::default(), |arena| arena.observed_box_sizes(t, ratio))
                }
                true => crate::dom::realm(scope, realm).observed_box_sizes(t, ratio),
                false => [0.0; 10],
            };
            Some((sizes, f64::from(crate::dom::realm(scope, realm).flat_depth(t))))
        })
        .collect()
}

// __dom.roTakeActive(id) -> null where the gather found nothing active of the observer (or it was disconnected since),
// else `[targets, sizes, shallowest]`: the active observations' targets, their sizes (ten numbers each, as the gather
// measured them), and the shallowest of their depths — each of them taken as reported, its size the one it last
// reported.
fn ro_take_active(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return rv.set_null() };
    let cid = realm_id(scope);
    let observers = &mut crate::dom::realm(scope, cid).resize_observers;
    let Some(observer) = observers.observer(id) else { return rv.set_null() };
    let active = std::mem::take(&mut observer.active);
    if active.is_empty() {
        return rv.set_null();
    }
    let mut shallowest = f64::INFINITY;
    for a in &active {
        if let Some(ob) = observer.observations.by_serial_mut(a.serial) {
            ob.last = [a.sizes[ob.box_at], a.sizes[ob.box_at + 1]];
        }
        shallowest = shallowest.min(a.depth);
    }
    if observer.observations.is_empty() {
        observers.observing.retain(|o| o.id != id);
        crate::dom::realm(scope, cid).note_observers();
    }
    let sizes: Vec<f64> = active.iter().flat_map(|a| a.sizes).collect();
    let targets: Vec<v8::Local<v8::Value>> = active.iter().map(|a| v8::Local::new(scope, &a.held)).collect();
    let targets = v8::Array::new_with_elements(scope, &targets);
    let sizes = crate::dom::f64_array(scope, &sizes);
    let shallowest = v8::Number::new(scope, shallowest);
    rv.set(v8::Array::new_with_elements(scope, &[targets.into(), sizes.into(), shallowest.into()]).into());
}
