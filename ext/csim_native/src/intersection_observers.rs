// Intersection observers (Intersection Observer §3): a realm's IntersectionObservers that observe anything, in creation
// order, each with its root, margin, thresholds, delay and whether it tracks visibility, and its targets' registrations
// (§3.2.7 IntersectionObserverRegistration: the previous threshold index, whether it was intersecting and visible, when
// it was last updated) — "run the update intersection observations steps" (§3.2.8): which targets are due, past the
// observer's delay, measured in the layout of their documents (intersection.rs) and, for one that tracks visibility,
// its painting (hit_test.rs), and the entries of those that moved queued (§3.2.5 "queue an IntersectionObserverEntry")
// until its notify task or `takeRecords()` takes them. The observers' objects, their callbacks and the entry objects are
// the bindings' (observers.js), which name each by the number `ioCreate` gave it.

use crate::clip_path::Clips;
use crate::dom::{nid_arg, realm_id, NodeId, NodeKind, RealmArena};
use crate::intersection::{Margin, Observation, NO_MARGIN};
use crate::observation_list::ObservationList;

struct Registration {
    // The target, held — a root, which the realm's context going lets go of (`discard_intersection_observers`).
    held: v8::Global<v8::Value>,
    // -1 at first, which differs from every index an update computes, so the first update reports.
    previous_index: f64,
    previous_intersecting: bool,
    previous_visible: bool,
    last_update: f64,
}

struct Observer {
    id: u32,
    // Its root (none: the implicit root, the document's viewport), the margin grown around it and the one around each
    // scrollport its targets are clipped to, its thresholds ascending,
    // its delay, and whether it tracks visibility — as its constructor made them (intersection.rs `ioOptions`).
    root: Option<NodeId>,
    margin: [Margin; 4],
    scroll_margin: [Margin; 4],
    thresholds: Vec<f64>,
    delay: f64,
    track_visibility: bool,
    // In the order observed: a target observed again keeps its place and its registration.
    targets: ObservationList<Registration>,
}

// An IntersectionObserverEntry queued (§3.2.5): its time, root bounds (none for a target in another document than its
// root's), the target's bounding box and its intersection with them (zeros for none), whether it is intersecting and
// visible, its ratio — and its target.
struct Entry {
    target: v8::Global<v8::Value>,
    numbers: [f64; ENTRY_NUMBERS],
}
const ENTRY_NUMBERS: usize = 16;

#[derive(Default)]
pub(crate) struct IntersectionObservers {
    // In creation order: ids only grow, and an observer joins as it first observes something, so it is kept sorted.
    observing: Vec<Observer>,
    next: u32,
    // Each observer's [[QueuedEntries]], by its number — the observers in the order they first queued one since the last
    // notify task: its notify list. An unobserve() or a disconnect() between the update and the task clears no entries
    // (the spec; Chrome drops them), so they are delivered then, never later with another update's.
    queued: Vec<(u32, Vec<Entry>)>,
    // Its document's IntersectionObserverTaskQueued flag: a notify task queued, not yet run.
    task_queued: bool,
    // The layout generation its last update ran on (observations.rs `due`), and when the update a target its observer's
    // delay skipped is owed — one timer at a time, the earliest asked for.
    pub(crate) last_generation: Option<u32>,
    delayed_until: Option<f64>,
}

impl IntersectionObservers {
    // Whether any of them observes anything.
    pub(crate) fn observing(&self) -> bool {
        !self.observing.is_empty()
    }
    fn observer(&mut self, id: u32) -> Option<&mut Observer> {
        self.observing.iter_mut().find(|o| o.id == id)
    }
    // Whether it holds observer `id` still: it observes something, or has entries queued.
    fn holds(&self, id: u32) -> bool {
        self.observing.iter().any(|o| o.id == id) || self.queued.iter().any(|(q, _)| *q == id)
    }
}

impl RealmArena {
    // Whether any of realm `cid`'s registrations' targets is another realm's node, as they now stand — an update finds
    // an adoption since, an unobserve or a disconnect may leave none — or is observed from a frame against the implicit
    // root, which the documents it is nested in move.
    pub(crate) fn note_intersection_foreign(&mut self, cid: i32) {
        let nested = self.live_container(cid).is_some();
        let foreign = self.intersection_observers.observing.iter().any(|o| nested && o.root.is_none() || o.targets.iter().any(|(_, t, _)| self.get(t).is_some_and(|n| n.realm != cid)));
        self.note_foreign(cid, crate::foreign_observations::INTERSECTION, foreign);
    }
    // Realm `cid`'s context disposed: its registrations' targets held no more, nor what they reach of its heap — and its
    // notify task gone with its event loop.
    pub(crate) fn discard_intersection_observers(&mut self, cid: i32) {
        let observers = if cid == self.cur() { Some(&mut self.intersection_observers) } else { self.parked_state(cid).map(|s| &mut s.intersection_observers) };
        if let Some(observers) = observers {
            observers.observing.clear();
            observers.queued.clear();
            observers.task_queued = false;
        }
        if let Some(st) = self.realm_state(cid) {
            st.note_observers();
        }
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "ioCreate", io_create);
    crate::dom::register(scope, ns, "ioObserve", io_observe);
    crate::dom::register(scope, ns, "ioUnobserve", io_unobserve);
    crate::dom::register(scope, ns, "ioDisconnect", io_disconnect);
    crate::dom::register(scope, ns, "ioUpdate", io_update);
    crate::dom::register(scope, ns, "ioNotifyList", io_notify_list);
    crate::dom::register(scope, ns, "ioTakeRecords", io_take_records);
    crate::dom::register(scope, ns, "ioHolds", io_holds);
    crate::dom::register(scope, ns, "ioDelayOver", io_delay_over);
}

// __dom.ioCreate() -> a new IntersectionObserver's number, which orders it among the realm's.
fn io_create(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let observers = &mut crate::dom::realm(scope, cid).intersection_observers;
    let id = observers.next;
    observers.next += 1;
    rv.set_uint32(id);
}

// __dom.ioObserve(id, targetNid, target, rootNid, margins, thresholds, trackVisibility, delay) -> whether the observer
// observes the target anew — not where it does already, nor where the realm's context is gone (its target would root
// it) — its initial notification owed at the next rendering update, never inside observe(). Its options are its
// constructor's (`ioOptions`: the root margin and the scroll margin `[top, topPercent, right, …]`, the thresholds
// ascending), its root -1 for the implicit one.
fn io_observe(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return rv.set_bool(false) };
    let Some(target) = nid_arg(scope, &args, 1) else { return rv.set_bool(false) };
    let node = args.get(2);
    let cid = realm_id(scope);
    if !node.is_object() || crate::dom::realm(scope, cid).context_gone(cid) {
        return rv.set_bool(false);
    }
    let root = nid_arg(scope, &args, 3);
    let flat = numbers(scope, args.get(4));
    let [margin, scroll_margin]: [[Margin; 4]; 2] = [0, 4].map(|from| {
        std::array::from_fn(|i| 2 * (from + i)).map(|at| Margin { value: flat.get(at).copied().unwrap_or(0.0), percent: flat.get(at + 1).is_some_and(|&p| p != 0.0) })
    });
    let thresholds = numbers(scope, args.get(5));
    let track_visibility = args.get(6).is_true();
    let delay = args.get(7).number_value(scope).unwrap_or(0.0);
    let held = v8::Global::new(scope, node);
    let arena = crate::dom::realm(scope, cid);
    arena.note_observed(cid, crate::foreign_observations::INTERSECTION, target);
    let observers = &mut arena.intersection_observers;
    if observers.observer(id).is_none() {
        let at = observers.observing.partition_point(|o| o.id < id);
        observers.observing.insert(at, Observer { id, root, margin, scroll_margin, thresholds, delay, track_visibility, targets: ObservationList::default() });
    }
    let observer = observers.observer(id).expect("inserted above");
    if observer.targets.contains(target) {
        return rv.set_bool(false);
    }
    observer.targets.push(target, Registration {
        held,
        previous_index: -1.0,
        previous_intersecting: false,
        previous_visible: false,
        last_update: f64::NEG_INFINITY
    });
    crate::dom::realm(scope, cid).note_observers();
    crate::observations::owe(scope, cid, crate::observations::INTERSECTION);
    rv.set_bool(true);
}

// The numbers of an array or a typed array — its length its own, never read through a `length` getter a page replaced.
fn numbers(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Vec<f64> {
    let len = if let Ok(list) = v8::Local::<v8::TypedArray>::try_from(value) {
        list.length() as u32
    } else if let Ok(list) = v8::Local::<v8::Array>::try_from(value) {
        list.length()
    } else {
        return Vec::new();
    };
    let list = v8::Local::<v8::Object>::try_from(value).expect("an array is an object");
    (0..len).filter_map(|i| list.get_index(scope, i).and_then(|v| v.number_value(scope))).collect()
}

// __dom.ioUnobserve(id, target) -> whether the realm still holds the observer (`ioHolds`): one left observing nothing,
// its entries taken, is no longer the realm's to visit.
fn io_unobserve(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return rv.set_bool(false) };
    let target = nid_arg(scope, &args, 1);
    let cid = realm_id(scope);
    let observers = &mut crate::dom::realm(scope, cid).intersection_observers;
    if let Some(observer) = observers.observer(id) {
        if let Some(target) = target {
            observer.targets.remove(target);
        }
        if observer.targets.is_empty() {
            observers.observing.retain(|o| o.id != id);
        }
    }
    let held = observers.holds(id);
    let arena = crate::dom::realm(scope, cid);
    arena.note_intersection_foreign(cid);
    arena.note_observers();
    rv.set_bool(held);
}

// __dom.ioDisconnect(id) -> whether the realm still holds the observer: it observes nothing, its entries queued kept.
fn io_disconnect(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    arena.intersection_observers.observing.retain(|o| o.id != id);
    let held = arena.intersection_observers.holds(id);
    arena.note_intersection_foreign(cid);
    arena.note_observers();
    rv.set_bool(held);
}

// __dom.ioUpdate(time) — "run the update intersection observations steps" (§3.2.8) for the realm's document at `time`,
// where it has any to run (observations.rs `due`: it observes anything, and they are owed or the layout moved since):
// each observer in creation order, each of its targets due — not updated within its delay — updated now, measured in
// the layout of its document (each realm laid out first, `geometry::lay_out_realms_of`: a frame's target is its
// document's) against the root's rectangle grown by the margin — a target in another document than its root's, or
// none, not observed: zeros — visible where it tracks visibility, intersects and a painting of its document shows it at
// its box (hit_test.rs `visible`); and an entry queued for each whose threshold index, intersecting or visible state
// differs from its registration's, which takes them as its previous ones — the notify task queued, where it is not
// queued already (`queue_notify_task`). A target its delay skipped is owed an update once the delay is over, whatever
// moves by then (`delay_update`).
fn io_update(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let time = args.get(0).number_value(scope).unwrap_or(0.0);
    let cid = realm_id(scope);
    if !crate::observations::due(scope, cid, crate::observations::INTERSECTION, |st| &mut st.intersection_observers.last_generation) {
        return;
    }
    // (…which are due, by observer: their nids and their objects)
    let observers = &mut crate::dom::realm(scope, cid).intersection_observers;
    let mut wait = f64::INFINITY;
    let mut due: Vec<(u32, Vec<(NodeId, v8::Global<v8::Value>)>)> = Vec::new();
    for observer in &mut observers.observing {
        let mut targets = Vec::new();
        for (_, t, r) in observer.targets.iter_mut() {
            if time - r.last_update < observer.delay {
                wait = wait.min(r.last_update + observer.delay - time);
                continue;
            }
            r.last_update = time;
            targets.push((t, r.held.clone()));
        }
        if !targets.is_empty() {
            due.push((observer.id, targets));
        }
    }
    // (…and whether any target is another realm's node, whose changes its realm's then ask this one's update for)
    crate::dom::realm(scope, cid).note_intersection_foreign(cid);
    if wait.is_finite() {
        delay_update(scope, cid, time, wait);
    }
    let mut queued = false;
    if due.is_empty() {
        return;
    }
    // (…every document they are in laid out first: its realm's)
    let mut nodes: Vec<NodeId> = due.iter().flat_map(|(_, ts)| ts.iter().map(|(t, _)| *t)).collect();
    nodes.extend(due.iter().filter_map(|(id, _)| crate::dom::realm(scope, cid).intersection_observers.observing.iter().find(|o| o.id == *id)?.root));
    // (…and those a target's is nested in, which an implicit root is measured through)
    let arena = &crate::dom::dom(scope).arena;
    let mut realms: Vec<i32> = Vec::new();
    for k in 0..nodes.len() {
        let mut at = arena.get(nodes[k]).map(|n| n.realm);
        while let Some(realm) = at.filter(|realm| !realms.contains(realm)) {
            realms.push(realm);
            let container = arena.live_container(realm);
            nodes.extend(container);
            at = container.and_then(|c| arena.get(c)).map(|n| n.realm);
        }
    }
    crate::geometry::lay_out_realms_of(scope, cid, &nodes);
    let kept = Clips::default();
    let mut measured: Vec<(u32, Vec<Measured>)> = Vec::with_capacity(due.len());
    for (id, targets) in due {
        let observer = crate::dom::realm(scope, cid).intersection_observers.observing.iter().find(|o| o.id == id).map(|o| (o.root, [o.margin, o.scroll_margin], o.thresholds.clone(), o.track_visibility));
        let Some((root, margins, thresholds, track)) = observer else { continue };
        let list = targets.into_iter().map(|(t, held)| measure(scope, root, &margins, &thresholds, track, t, held, &kept)).collect();
        measured.push((id, list));
    }
    // (…the visibility of every tracked intersecting target, one painting of each realm)
    let tracked: Vec<NodeId> = measured.iter().flat_map(|(_, ms)| ms.iter().filter(|m| m.tracked).map(|m| m.target)).collect();
    let visible = visible_targets(scope, &tracked);
    let observers = &mut crate::dom::realm(scope, cid).intersection_observers;
    for (id, ms) in measured {
        for mut m in ms {
            m.visible = m.tracked && visible.contains(&m.target);
            let Some(r) = observers.observer(id).and_then(|o| o.targets.get_mut(m.target)) else { continue };
            let index = m.observation.threshold_index as f64;
            let moved = index != r.previous_index || m.intersecting() != r.previous_intersecting || m.visible != r.previous_visible;
            r.previous_index = index;
            r.previous_intersecting = m.intersecting();
            r.previous_visible = m.visible;
            if !moved {
                continue;
            }
            queued = true;
            let entry = m.entry(time);
            match observers.queued.iter_mut().find(|(q, _)| *q == id) {
                Some((_, list)) => list.push(entry),
                None => observers.queued.push((id, vec![entry])),
            }
        }
    }
    if queued {
        queue_notify_task(scope, cid);
    }
}

// …the update owed `wait` ms after `time`, by a timer — owed now, the page would ask for a rendering update at every
// frame the delay lasts — where none is set for as early (the bindings' `intersectionDelayOver`, observers.js, which
// `ioDelayOver` answers).
fn delay_update(scope: &mut v8::PinScope<'_, '_>, cid: i32, time: f64, wait: f64) {
    let at = time + wait;
    let observers = &mut crate::dom::realm(scope, cid).intersection_observers;
    if observers.delayed_until.is_some_and(|due| due <= at) {
        return;
    }
    observers.delayed_until = Some(at);
    // (…not before it is due: a timer's delay is whole milliseconds, truncated)
    let set = crate::dom::host_step(scope, "intersectionDelayOver").and_then(|over| crate::timers::queue_task_in(scope, over, wait.ceil()));
    if set.is_none() {
        crate::dom::realm(scope, cid).intersection_observers.delayed_until = None;
    }
}
// __dom.ioDelayOver() — the delay a target was skipped for is over: its update owed.
fn io_delay_over(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).intersection_observers.delayed_until = None;
    crate::observations::owe(scope, cid, crate::observations::INTERSECTION);
}

// §3.2.5 "queue an intersection observer task" for realm `cid`'s document: where its IntersectionObserverTaskQueued flag
// is not set, set, and a task queued on the intersection observer task source that notifies its observers (the bindings'
// `notifyIntersectionObservers`, observers.js; `ioNotifyList` unsets the flag).
fn queue_notify_task(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let observers = &mut crate::dom::realm(scope, cid).intersection_observers;
    if observers.task_queued {
        return;
    }
    observers.task_queued = true;
    let queued = crate::dom::host_step(scope, "notifyIntersectionObservers").and_then(|notify| crate::timers::queue_task_at(scope, cid, notify, &[]));
    if queued.is_none() {
        crate::dom::realm(scope, cid).intersection_observers.task_queued = false;
    }
}

// One target as an update measured it: its observation (intersection.rs), the root's rectangle it was measured against,
// whether its visibility is to be asked, and what that was.
struct Measured {
    target: NodeId,
    held: v8::Global<v8::Value>,
    root_rect: Option<[f64; 4]>,
    observation: Observation,
    tracked: bool,
    visible: bool,
}
impl Measured {
    // (…true where it "intersects or is edge-adjacent" by the text, whatever the ratio — but WPT, Chrome and Firefox alike
    // hold it false below the first threshold, and the text to say so is an open issue, w3c/IntersectionObserver#432:
    // initial-observation-with-threshold.html)
    fn intersecting(&self) -> bool {
        self.observation.threshold_index > 0
    }
    fn entry(self, time: f64) -> Entry {
        let rect = |r: Option<[f64; 4]>| r.unwrap_or([f64::NAN; 4]);
        let zero = |r: Option<[f64; 4]>| r.unwrap_or([0.0; 4]);
        let o = &self.observation;
        let mut numbers = [0.0; ENTRY_NUMBERS];
        numbers[0] = time;
        numbers[1..5].copy_from_slice(&rect(self.root_rect));
        numbers[5..9].copy_from_slice(&zero(o.target));
        numbers[9..13].copy_from_slice(&zero(o.intersection));
        numbers[13] = f64::from(u8::from(self.intersecting()));
        numbers[14] = f64::from(u8::from(self.visible));
        numbers[15] = o.ratio;
        Entry { target: self.held, numbers }
    }
}
// …`target` against `root` (none: the viewport of the document `target` is in): in the layout of `target`'s realm, the
// root's rectangle that of the realm the root is in — its document's viewport for a document root. A target it skips —
// one with no box, not under its root — or a root of none has its root bounds zeros too: the text keeps the root's, WPT,
// Chrome and Firefox do not, and w3c/IntersectionObserver#137 is open on it (display-none.html, remove-element.html).
#[allow(clippy::too_many_arguments)]
fn measure(scope: &mut v8::PinScope<'_, '_>, root: Option<NodeId>, [margin, scroll]: &[[Margin; 4]; 2], thresholds: &[f64], track: bool, target: NodeId, held: v8::Global<v8::Value>, kept: &Clips) -> Measured {
    let none = || Measured { target, held: held.clone(), root_rect: Some([0.0; 4]), observation: Observation { target: None, intersection: None, ratio: 0.0, threshold_index: 0 }, tracked: false, visible: false };
    let realm_of = |scope: &mut v8::PinScope<'_, '_>, n: NodeId| crate::dom::dom(scope).arena.get(n).map(|n| n.realm);
    let Some(target_realm) = realm_of(scope, target) else { return none() };
    let measured = |observation: Observation, root_rect: Option<[f64; 4]>| {
        let root_rect = if observation.target.is_some() { root_rect } else { Some([0.0; 4]) };
        Measured { target, held: held.clone(), root_rect, tracked: track && observation.threshold_index > 0, observation, visible: false }
    };
    let Some(root) = root else {
        // (…"root margin … only applies when the target is … a same-origin-domain target", nor does the scroll margin,
        // and a cross-origin-domain one's entry has no root bounds)
        let arena = &crate::dom::dom(scope).arena;
        let top = arena.top_level_realm(target_realm);
        let same = arena.realms_same_origin_domain(target_realm, top);
        let (margin, scroll) = if same { (margin, scroll) } else { (&NO_MARGIN, &NO_MARGIN) };
        let observed = crate::intersection::observe_in_top_viewport(scope, target, margin, scroll, thresholds, kept);
        return observed.map_or_else(none, |(observation, bounds)| measured(observation, Some(bounds).filter(|_| same)));
    };
    let root_el = Some(root).filter(|&r| crate::dom::dom(scope).arena.get(r).is_some_and(|n| n.kind == NodeKind::Element));
    let root_doc = root_el.map_or(Some(root), |el| crate::dom::node_document(scope, el));
    if crate::dom::node_document(scope, target) != root_doc {
        return none();
    }
    // (…the root's rectangle: the root element's, or the viewport of the document)
    let (observation, root_rect) = crate::rendered::measured_in(scope, target_realm, kept, |arena| {
        let rect = arena.root_intersection_rect(root_el, margin, Some(scroll));
        (arena.observe_intersection(target, root_el, rect, scroll, thresholds, kept), arena.root_intersection_rect(root_el, margin, None))
    });
    measured(observation, root_rect)
}
// …and which of `targets` a painting of its realm shows at its box (hit_test.rs `visible`).
fn visible_targets(scope: &mut v8::PinScope<'_, '_>, targets: &[NodeId]) -> Vec<NodeId> {
    let mut by_realm: Vec<(i32, Vec<NodeId>)> = Vec::new();
    for &t in targets {
        let Some(r) = crate::dom::dom(scope).arena.get(t).map(|n| n.realm) else { continue };
        match by_realm.iter_mut().find(|(q, _)| *q == r) {
            Some((_, list)) => list.push(t),
            None => by_realm.push((r, vec![t])),
        }
    }
    let mut shown = Vec::new();
    for (r, list) in by_realm {
        shown.extend(crate::hit_test::painting_in(scope, r, |p| list.iter().copied().filter(|&t| p.visible(t)).collect::<Vec<_>>()).unwrap_or_default());
    }
    shown
}

// __dom.ioNotifyList() -> "notify intersection observers": its document's IntersectionObserverTaskQueued flag unset, and
// the numbers of the observers with entries queued, in the order they first queued one; each one's entries taken by
// `ioTakeRecords`, which takes it off the list.
fn io_notify_list(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).intersection_observers.task_queued = false;
    let ids: Vec<u32> = crate::dom::realm(scope, cid).intersection_observers.queued.iter().map(|(id, _)| *id).collect();
    let ids: Vec<v8::Local<v8::Value>> = ids.into_iter().map(|id| v8::Integer::new_from_unsigned(scope, id).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &ids).into());
}

// __dom.ioTakeRecords(id) -> the observer's queued entries, taken (`takeRecords()`, and its notify task): null for none,
// else `[targets, numbers]` — sixteen numbers an entry: its time, the root bounds (NaN for none), the target's bounding
// box, the intersection rectangle, whether it is intersecting and visible (1 or 0), and the ratio.
fn io_take_records(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return rv.set_null() };
    let cid = realm_id(scope);
    let queued = &mut crate::dom::realm(scope, cid).intersection_observers.queued;
    let Some(at) = queued.iter().position(|(q, _)| *q == id) else { return rv.set_null() };
    let (_, entries) = queued.remove(at);
    let numbers: Vec<f64> = entries.iter().flat_map(|e| e.numbers).collect();
    let targets: Vec<v8::Local<v8::Value>> = entries.iter().map(|e| v8::Local::new(scope, &e.target)).collect();
    let targets = v8::Array::new_with_elements(scope, &targets);
    let numbers = crate::dom::f64_array(scope, &numbers);
    rv.set(v8::Array::new_with_elements(scope, &[targets.into(), numbers.into()]).into());
}

// __dom.ioHolds(id) -> whether the realm holds the observer still: it observes something, or has entries queued.
fn io_holds(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    rv.set_bool(crate::dom::realm(scope, cid).intersection_observers.holds(id));
}
