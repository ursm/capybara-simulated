// The work a document's load event waits for that is a task of its own (HTML "delay the load event"): a style sheet's
// `load`, a frame's build, a plugin's — each queued as a task, so the window's `load` could otherwise beat it. Each is a
// GATE: run at most once, whoever gets there first — its own task, or the flush that fires the window's load. What each
// runs is the bindings' (bridge.entry.js `subresourceGate`), kept with it here — let go of with it, run or not; which gate
// is due, and when, is decided here.

use crate::dom::{realm, realm_id, NodeId};

// A gate: its number, the element whose work it is (none for one of no element), and whether it is late — a resource
// whose server took its time (a test's own `?pipe=trickle(dN)` exists to be observed not yet loaded), which the flush
// leaves to its own timer rather than collapse the delay it demonstrates.
struct Gate {
    id: u32,
    el: Option<NodeId>,
    delayed: bool,
    // Whether its work is a frame's build, none of its document's own fetches.
    frame: bool,
    // …and which of them its task comes with (`task_source`): 0 a script's of a `javascript:` URL, 1 a document's that no network
    // gives, 2 any other.
    tier: u8,
    // …and whether, late, it delays the load all the same: a script's fetch whose server took time (script_fetch.rs),
    // which "the end" waits for however long.
    holds: bool,
    // Its place in the event loop's sequence as it was made, its task's: what the flush runs them in the order of.
    order: u64,
    // What it runs.
    work: v8::Global<v8::Function>,
    // When its task is queued for, on the event loop's clock.
    due_at: f64,
}
// (…taken, its work is under way until it ends: a server's `sleep` in a script's fetch runs the event loop inside it, whose
// `load` must not come before it, HTML "the end" spinning until the set of scripts that will execute as soon as possible
// is empty)

// A realm's gates (`RealmState::load_gates`).
#[derive(Default)]
pub(crate) struct LoadGates {
    gates: Vec<Gate>,
    next: u32,
    running: Vec<(u32, bool)>,
}

impl LoadGates {
    // None of them any more: the document they were of is being replaced.
    pub(crate) fn forget(&mut self) {
        self.gates.clear();
        self.running.clear();
    }
    // Whether a gate's work is still to run.
    pub(crate) fn pending(&self) -> bool {
        !self.gates.is_empty()
    }
    // Whether a gate's work is under way (`loadGateEnd`).
    pub(crate) fn running(&self) -> bool {
        !self.running.is_empty()
    }
    // When the earliest gate still to run is due, on the clock: none where none is.
    pub(crate) fn earliest_due(&self) -> Option<f64> {
        self.gates.iter().map(|g| g.due_at).reduce(f64::min)
    }
    // Whether a gate late on purpose delays the load still (`Gate::holds`).
    pub(crate) fn holding(&self) -> bool {
        self.gates.iter().any(|g| g.holds)
    }
    // A frame `container`'s build held for its response (frame_response.rs `FRAME_LATER`) let go of: the navigation it was
    // of superseded — another begun, a stop(), the frame removed — the load waiting for it no more.
    pub(crate) fn forget_held_frame(&mut self, container: NodeId) {
        self.gates.retain(|g| !(g.frame && g.holds && g.el == Some(container)));
    }
    // …and any build of it, the frame removed: nothing of it is in flight.
    pub(crate) fn forget_frame(&mut self, container: NodeId) {
        self.gates.retain(|g| !(g.frame && g.el == Some(container)));
    }
    // Whether a fetch of the document's own is waiting on a gate, or one's work is under way: not a frame's.
    pub(crate) fn own_fetches(&self) -> bool {
        self.gates.iter().any(|g| !g.frame) || self.running.iter().any(|&(_, frame)| !frame)
    }
}

// The flush is bounded: flushing one can queue another (a frame's document brings its own sheets, a script's `load` the next
// script of a chain, which HTML "the end" waits for however long), and a document that keeps queuing them would otherwise
// never load. As the boot's own drain of them is (browser.rb `BOOT_SCRIPT_DRAIN_MAX_ITER`).
const FLUSH_ROUNDS: usize = 300;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "loadGate", load_gate_op);
    crate::dom::register(scope, ns, "loadGateTake", load_gate_take_op);
    crate::dom::register(scope, ns, "loadGateEnd", load_gate_end_op);
}

// Gate `id` of realm `cid`'s let go of, still to run: the work it was for gone — an image request a later one aborted
// (image_requests.rs) — its task running nothing, the load waiting for it no more.
pub(crate) fn drop_gate(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: u32) {
    if let Some(gates) = gates_of(scope, cid) {
        gates.gates.retain(|g| g.id != id);
    }
}

// Gate `id` of realm `cid`'s, a frame's build's, the gate of a task of source `source` (timers.rs `timerAdd`), which the flush
// runs it among the frames' by.
pub(crate) fn task_source(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: u32, source: i32) {
    if let Some(gate) = gates_of(scope, cid).and_then(|g| g.gates.iter_mut().find(|g| g.id == id)) {
        gate.tier = match source {
            0 => 0,
            crate::timers::UNFETCHED => 1,
            _ => 2,
        };
    }
}

fn gates_of<'s>(scope: &'s mut v8::PinScope<'_, '_>, cid: i32) -> Option<&'s mut LoadGates> {
    realm(scope, cid).realm_state_mut(cid).map(|s| &mut s.load_gates)
}

// __dom.loadGate(el, delayed, holds, speculative, work, due) -> the number of a new gate of the calling realm's document for
// the element `el` (null for none), running `work`, `delayed` one late on purpose — that the load waits for all the same,
// `holds` — its place in the event loop's sequence a speculative fetch's (`speculative`: timers.rs `SPECULATIVE`), its task
// queued for `due` ms after now.
fn load_gate_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(work) = v8::Local::<v8::Function>::try_from(args.get(4)) else { return rv.set_uint32(0) };
    let work = v8::Global::new(scope, work);
    let el = crate::node_handle::nid_of(scope, args.get(0));
    let delayed = args.get(1).is_true();
    let holds = delayed && args.get(2).is_true();
    let speculative = args.get(3).is_true();
    let due = args.get(5).number_value(scope).unwrap_or(0.0);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let due_at = arena.event_loop.now() + due.max(0.0);
    let frame = el.is_some_and(|el| arena.get(el).is_some_and(|n| n.is_frame()) || arena.frame_nav_has(el, crate::frame_navigation::BUILD_QUEUED));
    let order = arena.task_place(cid, speculative);
    let Some(gates) = gates_of(scope, cid) else { return rv.set_uint32(0) };
    gates.next += 1;
    let id = gates.next;
    gates.gates.push(Gate { id, el, delayed, frame, tier: 2, holds, order, work, due_at });
    rv.set_uint32(id);
}

// __dom.loadGateTake(id) -> what the gate `id` runs, where it is still to run — taken: it runs now, and never again —
// null where not.
fn load_gate_take_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    match gates_of(scope, cid).and_then(|g| take(g, id)) {
        Some(work) => rv.set(v8::Local::new(scope, work).into()),
        None => rv.set_null(),
    }
}
fn take(gates: &mut LoadGates, id: u32) -> Option<v8::Global<v8::Function>> {
    let at = gates.gates.iter().position(|g| g.id == id)?;
    let gate = gates.gates.remove(at);
    gates.running.push((id, gate.frame));
    Some(gate.work)
}
// __dom.loadGateEnd(id) — the work of the gate `id` over: its document's load asked about again by the bindings.
fn load_gate_end_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    if let Some(gates) = gates_of(scope, cid) {
        gates.running.retain(|&(running, _)| running != id);
    }
}

pub(crate) fn flush(scope: &mut v8::PinScope<'_, '_>, cid: i32, run: v8::Local<'_, v8::Function>) {
    let document = realm(scope, cid).realm_document(cid);
    for _ in 0..FLUSH_ROUNDS {
        // (…in the order their tasks would have run in: a speculative fetch's ahead of what the parse queued meanwhile
        // — and the frames' in the places of the frames', by their tiers)
        let candidates: Vec<(u32, Option<NodeId>)> = match gates_of(scope, cid) {
            Some(g) => {
                let mut queued: Vec<&Gate> = g.gates.iter().filter(|g| !g.delayed).collect();
                queued.sort_unstable_by_key(|g| (g.order, g.id));
                let mut frames: Vec<&Gate> = queued.iter().copied().filter(|g| g.frame).collect();
                frames.sort_by_key(|g| g.tier);
                let mut frames = frames.into_iter();
                queued.into_iter().filter_map(|g| if g.frame { frames.next() } else { Some(g) }).map(|g| (g.id, g.el)).collect()
            }
            None => return,
        };
        let due: Vec<u32> = candidates.into_iter().filter(|&(_, el)| el.is_none_or(|el| crate::node_handle::node_document_of(scope, el) == document)).map(|(id, _)| id).collect();
        if due.is_empty() {
            break;
        }
        for id in due {
            let Some(work) = gates_of(scope, cid).and_then(|g| take(g, id)) else { continue };
            let id = v8::Integer::new_from_unsigned(scope, id).into();
            let work = v8::Local::new(scope, work).into();
            let undefined = v8::undefined(scope).into();
            v8::tc_scope!(let tc, scope);
            run.call(tc, undefined, &[id, work]);
            if tc.has_terminated() {
                return;
            }
        }
    }
}
