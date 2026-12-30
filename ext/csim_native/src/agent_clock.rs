// The clock a realm's `Date` and `performance.now()` read (High Resolution Time §4-5): its virtual clock — the time its
// event loop has reached (timers.rs `clockNow`), which only an event loop step or a host's wait moves — and, beside it,
// the real time its agent's scripts have run for, which no step moves: a script that spins until `Date.now()` has gone
// on by 50 ms sees it go on all the same, as it would in a browser.
//
// Only the time INSIDE a script turn counts. A turn opens at the agent's first read of the clock after its last
// microtask checkpoint and closes as the next one completes (V8's microtasks-completed callback on every queue of the
// agent: `csim_agent_checkpoint_done`) — the end of the task, its microtasks run, not the first microtask after the read
// — or at the end of the event loop step it is in (`agentIdle`), whichever comes first. What passes between turns — the host waiting between polls, serving a
// request — is the virtual clock's to show, which the host moves for it: counted on both, a page at rest ran its `Date`
// at twice its timers' pace (a `setTimeout(…, 3000)` read 5,400 ms of `performance.now()`). Nor does the part of a
// script's wait inside a synchronous host call (`agentWait`) that the virtual clock shows: a server's sleep the host
// moved it by, a worker's answer — the rest of the wait real time the script spent, as a network's would be.
//
// The script time is the agent's — its isolate's, one event loop for every realm of it. Another agent's work is none of
// it: what crosses from one agent to another — a message, a worker's answer — carries its sender's time, and lands no
// earlier (timers.js `atItsTime`): a service worker spinning 2 s in its fetch event answers 2 s on, on the page's clock.
// The two together are the agent's one clock, and so is where another agent's message holds it (`AgentTime::held`): the
// window realms of one agent, one event loop, read and schedule on it (timers.rs `EventLoop`), each from where it stood as
// its time origin was taken. (Held a realm at a time, a page stood 700 ms behind its frame, whose busy worker's answer had
// brought the frame on, and its timers fell due that much before what it asked the same worker.)
//
// A document's `Date` begins at the wall clock (the host's `clockEpochMs`), as its server's `Time.now` does — so after a
// long fast-forward the next document's `Date` falls back to the wall clock, behind where the last one's had gone: a
// page's `Date` minutes ahead of its server misreads every "x minutes ago" and every expiry. Its `performance.now()`
// begins at 0, and neither goes back within it.
use rustc_hash::FxHashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::dom::{dom, realm_id, register, register_fast, Dom, RealmArena, RealmState};

// An agent's script time: the turns closed, in milliseconds; the turn open, from when
// it opened; and the synchronous host calls it waits inside, since when the outermost began, and the event loop's clock
// as each began with the number it was begun as (unload_walks.rs `next_mark`) and when; and the real time of those nested
// in the outermost that were none of the script's at all (`agentWait`'s `whole`), which its end takes out with the rest.
// And its clock as last read, which no read goes back from — the time it reached, its virtual clock and script time
// together, and the script time alone, what a wait's end takes out of which (`agentWait`) not out of these — and the time
// on it another agent's message, or a timer, brought it on to (`clockAtLeast`), which it reads no earlier than until its
// own passes it.
#[derive(Default)]
pub(crate) struct AgentTime {
    closed: f64,
    open: Option<Instant>,
    waits: Vec<(f64, u32, Instant)>,
    wait_began: Option<Instant>,
    excused: f64,
    reached: f64,
    ran: f64,
    held: Floor,
}

// The agent's clock as it stands: its own time, the script time the floors run on with, and where it is held.
#[derive(Clone, Copy)]
struct Stands {
    own: f64,
    ran: f64,
    held: f64,
}
impl Stands {
    fn now(&self) -> f64 {
        self.own.max(self.held)
    }
}

impl AgentTime {
    // Its clock now, the event loop's virtual clock at `clock`: a script's read, which opens the agent's turn (`open`) — or
    // the host's, which opens none and leaves the time last read where it was.
    fn stands(&mut self, clock: f64, open: bool) -> Stands {
        let script = self.script_time(open);
        let now = self.stood(clock, script);
        if open {
            (self.reached, self.ran) = (now.own, now.ran);
        }
        now
    }
    // …at the script time `script`.
    fn stood(&self, clock: f64, script: f64) -> Stands {
        let ran = script.max(self.ran);
        Stands { own: (clock + script).max(self.reached), ran, held: self.held.now(ran) }
    }
    // …to the host a script waits for (`agentWait`), as the wait began: how much of its real time since is the script's is
    // told as it ends.
    fn stands_waiting(&self, clock: f64) -> Stands {
        self.stood(clock, self.now(self.wait_began.unwrap_or_else(Instant::now)))
    }
    fn now(&self, at: Instant) -> f64 {
        self.closed + self.open.map_or(0.0, |o| at.saturating_duration_since(o).as_secs_f64() * 1000.0)
    }
    // …now: a script's read, which opens the agent's turn (`open`), or the host's.
    pub(crate) fn script_time(&mut self, open: bool) -> f64 {
        let at = Instant::now();
        if open {
            self.open.get_or_insert(at);
        }
        self.now(at)
    }
    fn close(&mut self, at: Instant) {
        self.closed = self.now(at);
        self.open = None;
    }
    // The waits a terminated script left raised — it ran no `finally` to end them — ended: those begun after number
    // `mark`, as the host's entry that failed was made (unload_walks.rs `end_left_open_since`), not one under way below
    // it, which another entry began. How many.
    pub(crate) fn end_waits_since(&mut self, mark: u32) -> usize {
        let kept = self.waits.iter().take_while(|&&(_, id, _)| !crate::unload_walks::begun_after(id, mark)).count();
        let ended = self.waits.len() - kept;
        self.waits.truncate(kept);
        if self.waits.is_empty() {
            self.wait_began = None;
            self.excused = 0.0;
        }
        ended
    }
}

// A realm's time origin: what its `Date` read at its high resolution time 0 (in milliseconds since the epoch, before
// any time-travel offset its host adds), and its virtual clock then and how far its agent's clock stood past it (less the
// real time its start took, which its clock begins with) — and that offset, its `Date` and `performance.timeOrigin` add.
//
// The offset is the host's clock's off the real one: Ruby specs that `freeze_time(...)` / `travel_to(...)` shift
// `Time.now` server-side, and the in-process app's rendering, model factories and trend computations all observe the
// moved value — so client-side date math (Discourse's `moment()` calls in admin-dashboard-tab.js → `last 30 days`
// window, freshly-typed `created_at`) would diverge from what the server just sent. Fixed with the origin, as HR-Time
// fixes a global's time origin as the global is made: read as the host boots a window's document (`clockEpochSet`), a
// frame's the realm's that made it, its parent (`timeTravelFrom`), a pop-up's what the host says as its document loads
// (`timeTravelSet`: its opener's, unless the host's clock has moved since — Browser#window_travel_offset_ms), a worker's
// its maker's. Never read
// again for a live realm — under a frozen `Time.now` the offset shrinks with real time, and a pop-up's load that read it
// again moved its opener's `performance.timeOrigin` back a second mid-life; a `travel_back` reaches the next document
// loaded. (Frames and pop-ups read the real clock, a day behind the page under `travel_to(1.day.from_now)`, when only
// the page's own realm had the offset.)
#[derive(Clone, Copy)]
pub(crate) struct TimeOrigin {
    epoch: f64,
    clock: f64,
    past: f64,
    travel: f64,
}

impl TimeOrigin {
    // …taken as the agent's clock reads `at`, its event loop's time `clock` (`EventLoop::now`).
    fn taken(epoch: f64, clock: f64, at: f64, travel: f64) -> Self {
        TimeOrigin { epoch, clock, past: at - clock, travel }
    }
    // The agent's `Date` scale (`EventLoop::agent_epoch`), the first origin taken in the agent's: its `Date` at clock 0,
    // no script time.
    fn agent_epoch(&self) -> f64 {
        self.epoch - self.clock - self.past
    }
    // …and how far it stands ahead of this origin's `Date` at any time: none for the first document's, and for one made
    // after a fast-forward — a next page's, whose `Date` began again at the wall clock — the distance the virtual clock ran
    // ahead of real time.
    fn agent_shift(&self, agent_epoch: f64) -> f64 {
        agent_epoch - self.agent_epoch()
    }
    // The event loop's time as the origin was taken.
    pub(crate) fn clock(&self) -> f64 {
        self.clock
    }
    // …taken at the clock's earlier `at` instead: its `Date` as much earlier (the script time since, the realm's none).
    pub(crate) fn backdate(&mut self, at: f64) {
        if at < self.clock {
            self.epoch -= self.clock - at;
            self.clock = at;
        }
    }
    // The realm's high resolution time as its agent's clock reads `at`.
    fn hr(&self, at: f64) -> f64 {
        at - self.clock - self.past
    }
}

fn system_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

unsafe extern "C" {
    fn csim_watch_checkpoints(isolate: v8::UnsafeRawIsolatePtr, context: *const v8::Context);
}

// A time a clock reads no earlier than from when it was brought on to it, at the script time `ran` then: it runs on from
// there with the agent's scripts, as a clock does under a script — one spinning until its clock has gone on by 100 ms
// takes 100 ms — and stands still under the virtual clock, whose moves take up the lead. (It stood still under the scripts
// too, until they had passed it: a worker whose page had spun 400 ms before its message spun 500 ms for its 100, and one
// busy in turn after turn as much longer each time.)
#[derive(Clone, Copy, Default)]
struct Floor {
    at: f64,
    ran: f64,
}
impl Floor {
    fn now(&self, ran: f64) -> f64 {
        self.at + (ran - self.ran)
    }
    // Brought on to `at`, where it stands before it.
    fn raise(&mut self, at: f64, ran: f64) {
        if at > self.now(ran) {
            *self = Floor { at, ran };
        }
    }
}

// What a realm's clock reads beside its agent's (`RealmState::clock`): whether the realm is a worker's
// (`clockWorkerRealm`), and the worker's catching up with its window.
#[derive(Default)]
pub(crate) struct RealmClock {
    worker: bool,
    window: WorkerClock,
}

// A worker's clock is its window's (Browser#run_worker): the window's time as it last caught up with it — its `Date`,
// virtual clock and scripts' time together — and the worker's own time since, its virtual moves and its scripts' (its
// agent's high resolution time), from its creation until it first catches up. Not its own scripts' time from before
// then on top: that the window's clock went on through as well, as the host stepped it — a worker spinning 20 ms of
// every 50 read its page's `Date` 1.2 s ahead after 6 s, and one whose start took 25 ms of real time read that far ahead
// for good. Never back: where the worker's own time since ran ahead of the window's (its scripts longer than the
// window's step), it runs on from there (`Floor`) until the window's passes it. The window's own time, that is, its
// virtual clock's and its scripts': where the window's clock is held the worker's is held with it, `held`, its own
// time beneath running on with the window's virtual clock as the window's does — a worker caught up with a held
// window's time ran on from there by every step of the window's virtual clock beneath it, its `Date` 30 ms ahead of
// the page's after a busy answer.
#[derive(Default)]
struct WorkerClock {
    // The window's `Date` it last caught up with, and its own high resolution time and virtual clock then (`caughtUp`).
    caught_up: Option<(f64, f64, f64)>,
    // The time it has read beneath the window's hold, never back; and where the window's clock is held.
    last: Floor,
    held: Floor,
    // How far the agent's `Date` scale — the time every message's wire carries (`agent_shift_of`) — stood ahead of its
    // maker's document's `Date` as it began (`clockEpochSet`): the worker's `Date` stands that far behind it, whatever
    // documents come after. A next page's `Date` begins again at the wall clock; on the agent's scale, a service worker's
    // tick count after a 20 s page landed at the next page's own time, not 18.8 s on — and a pop-up's worker, whose opener
    // navigated, read its pop-up's messages at their own time, not that much ahead.
    anchor_shift: f64,
}

impl WorkerClock {
    // Its own time beneath the window's hold: the window's time it caught up with and its own high resolution time `hr`
    // since — or, before it first caught up, its `Date` from its time origin `epoch` on.
    fn own(&mut self, epoch: f64, hr: f64, ran: f64) -> f64 {
        let raw = match self.caught_up {
            None => epoch + hr,
            Some((date, at_hr, _)) => date + (hr - at_hr),
        };
        self.last.raise(raw, ran);
        self.last.now(ran)
    }
}

// A read of a realm's clock: its time origin's `Date`, its high resolution time on its agent's clock and where that is
// held, the script time its floors run on with, and its clock's state.
struct Read<'a> {
    epoch: f64,
    travel: f64,
    hr: f64,
    held: f64,
    ran: f64,
    clock: &'a mut RealmClock,
}

impl Read<'_> {
    // The realm's own time, in milliseconds since the epoch before any offset: its agent's, a worker's on its window's
    // clock — what a message's time is judged against (timers.js `atItsTime`), no lift of a message's in it.
    fn own(&mut self) -> f64 {
        if !self.clock.worker {
            return self.epoch + self.hr;
        }
        let window = &mut self.clock.window;
        window.own(self.epoch, self.hr, self.ran).max(window.held.now(self.ran))
    }
    // …and held where a message or a timer brought it on (`clockAtLeast`): its high resolution time.
    fn hr_now(&mut self) -> f64 {
        (self.own() - self.epoch).max(self.held)
    }
    // How far its window's clock, where a message holds that (`WorkerClock::held`), stands ahead of a worker's own: what a
    // timer it sets falls due later by (`timer_times`). Not its own scripts' lead over its window, nor a window's message's
    // lift of it: the script time of the driver's own work — a `fetch` event's construction, the turn a message was posted
    // in — would move its timers by however fast the machine ran (a service worker's 100 ms timer fell due at 152 against
    // 112); those run lifted.
    fn worker_lead(&mut self) -> f64 {
        let window = &mut self.clock.window;
        let ahead = window.held.now(self.ran) - window.own(self.epoch, self.hr, self.ran);
        if ahead > 0.0 { ahead.floor() } else { 0.0 }
    }
}

// Realm `cid`'s clock read now: a page's read, which opens the agent's turn (`open`), or the host's (`AgentTime::stands`).
fn read(d: &mut Dom, cid: i32, open: bool) -> Read<'_> {
    let now = d.agent_time.stands(d.arena.event_loop.clock, open);
    read_at(&mut d.arena, cid, now)
}
fn read_at(arena: &mut RealmArena, cid: i32, now: Stands) -> Read<'_> {
    let state = state_of(arena, cid, now);
    let origin = state.time_origin.expect("state_of takes one");
    Read { epoch: origin.epoch, travel: origin.travel, hr: origin.hr(now.own), held: origin.hr(now.held), ran: now.ran, clock: &mut state.clock }
}

// Realm `cid`'s state, its time origin taken where it has none: a realm of a window the host booted has its own
// (`clockEpochSet`); any other — a frame's, a pop-up's this isolate made — reads its `Date` on from its main realm's, as
// one agent's clock, with its host's offset, its high resolution time beginning now. (Neither where the main realm has
// none: the time now, no offset.)
fn state_of(arena: &mut RealmArena, cid: i32, now: Stands) -> &mut RealmState {
    if arena.realm_state(cid).and_then(|s| s.time_origin).is_none() {
        let main = (cid != 0).then(|| arena.realm_state(0)).flatten().and_then(|s| s.time_origin);
        let (epoch, travel) = match main {
            Some(o) => (o.epoch + o.hr(now.now()), o.travel),
            None => (system_now(), 0.0),
        };
        let origin = TimeOrigin::taken(epoch, arena.event_loop.now(), now.now(), travel);
        arena.event_loop.agent_epoch.get_or_insert(origin.agent_epoch());
        arena.enter(cid).time_origin = Some(origin);
    }
    arena.realm_state_mut(cid).expect("a realm with a time origin has state")
}
// …as the host has it: no turn opened.
fn realm_state_now(d: &mut Dom, cid: i32) -> &mut RealmState {
    let now = d.agent_time.stands(d.arena.event_loop.clock, false);
    state_of(&mut d.arena, cid, now)
}

// How far the agent's `Date` scale stands ahead of realm `cid`'s `Date` (`TimeOrigin::agent_shift`): a window's messages
// leave on the agent's scale and come in from it (timers.js `atItsTime`), so a worker that outlives the document it was
// made by — or one a pop-up made, whose opener navigates — reads them all on one scale, the agent's, whatever document
// posted them. A worker's, its maker's as it began (`WorkerClock::anchor_shift`).
pub(crate) fn agent_shift_of(d: &mut Dom, cid: i32) -> f64 {
    let state = realm_state_now(d, cid);
    if state.clock.worker {
        return state.clock.window.anchor_shift;
    }
    let origin = state.time_origin.expect("state_of takes one");
    let agent_epoch = d.arena.event_loop.agent_epoch.unwrap_or_else(|| origin.agent_epoch());
    origin.agent_shift(agent_epoch)
}

// (…and, of a realm a window's agent makes — a frame's, a pop-up's — its time origin taken as it begins: HTML's "create a
// new browsing context and document" sets it there, not at its first read of the clock)
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32, context: v8::Local<'_, v8::Context>) {
    register_fast(scope, ns, "hrNow", hr_now, HR_NOW_FAST, context_id);
    register_fast(scope, ns, "dateNow", date_now, DATE_NOW_FAST, context_id);
    register_fast(scope, ns, "perfNow", perf_now_op, PERF_NOW_FAST, context_id);
    register(scope, ns, "realmTime", realm_time);
    register(scope, ns, "workerOrigin", worker_origin_op);
    register(scope, ns, "wireNow", wire_now);
    register(scope, ns, "windowTimeHere", window_time_here);
    register(scope, ns, "navigationClock", navigation_clock);
    register(scope, ns, "navigationDispatched", navigation_dispatched);
    register(scope, ns, "navigationAnswered", navigation_answered);
    register(scope, ns, "spentSince", spent_since);
    register(scope, ns, "timeOrigin", time_origin);
    register(scope, ns, "clockAtLeast", clock_at_least);
    register(scope, ns, "caughtUp", caught_up);
    register(scope, ns, "clockTell", clock_tell);
    register(scope, ns, "clockPublish", clock_publish);
    register(scope, ns, "clockEpochSet", clock_epoch_set);
    register(scope, ns, "clockWorkerRealm", clock_worker_realm);
    register(scope, ns, "timeTravelSet", time_travel_set);
    register(scope, ns, "timeTravelFrom", time_travel_from);
    register(scope, ns, "agentWait", agent_wait);
    register(scope, ns, "agentExcuse", agent_excuse);
    register(scope, ns, "agentIdle", agent_idle);
    // SAFETY: a live context's handle, which the shim reads its microtask queue from.
    unsafe { csim_watch_checkpoints(scope.as_raw_isolate_ptr(), &*context) };
    let d = dom(scope);
    if context_id != 0 {
        realm_state_now(d, context_id);
    } else if d.arena.agent_realms_alone() {
        // (…and a next page's, where no window of the agent's goes on beside it, held nowhere: the time the last one's
        // workers brought it on to is none of its own)
        d.agent_time.held = Floor::default();
        d.arena.event_loop.lead_ends();
    }
}

// A microtask checkpoint of one of the isolate's queues has completed (v8_shim.cc `csim_watch_checkpoints`): the agent's
// turn over — unless it is one inside a synchronous wait (a step the host runs in it), whose end closes the turn's
// account first: `agentWait`.
#[unsafe(no_mangle)]
extern "C" fn csim_agent_checkpoint_done(isolate: v8::UnsafeRawIsolatePtr) {
    let mut ptr = isolate;
    // SAFETY: V8 calls this on the isolate's own thread, with no borrow of the engine's state held across the checkpoint.
    let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut(&mut ptr) };
    if let Some(dom) = isolate.get_slot_mut::<Dom>() {
        let time = &mut dom.agent_time;
        if time.waits.is_empty() && time.open.is_some() {
            time.close(Instant::now());
        }
    }
}

const NUMBER_FAST: v8::fast_api::CFunctionInfo = v8::fast_api::CFunctionInfo::new(
    v8::fast_api::Type::Float64.as_info(),
    &[v8::fast_api::Type::V8Value.as_info(), v8::fast_api::Type::CallbackOptions.as_info()],
    v8::fast_api::Int64Representation::Number,
);

// __dom.hrNow() -> the calling realm's high resolution time: milliseconds since its time origin, on its agent's clock —
// its virtual clock and the script time since then — held where a message or a timer brought it on; a worker's on its
// window's clock. Uncoarsened, as `Date` reads it too (`perfNow` coarsens it).
fn hr_now(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_double(read(dom(scope), cid, true).hr_now());
}
fn hr_now_fast(_receiver: v8::Local<v8::Value>, options: *mut v8::fast_api::FastApiCallbackOptions) -> f64 {
    crate::dom::fast_dom_mut(options).map_or(0.0, |(d, cid)| read(d, cid, true).hr_now())
}
const HR_NOW_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(hr_now_fast as _, &NUMBER_FAST)];

// "Coarsen time" (High Resolution Time §10.1): a time down to its realm's clock's resolution — 5 microseconds where the
// realm is cross-origin isolated, 100 otherwise — with none of the jitter the algorithm allows: the same read gives the
// same value every run.
fn resolution(d: &Dom, cid: i32) -> f64 {
    let isolated = d.arena.realm_state(cid).is_some_and(|s| s.location.cross_origin_isolated());
    if isolated { 0.005 } else { 0.1 }
}
fn coarsen(t: f64, resolution: f64) -> f64 {
    // (…by the ticks a millisecond holds, a whole number, as no fraction of one is exact)
    let ticks = (1.0 / resolution).round();
    (t * ticks).floor() / ticks
}
// Realm `cid`'s current high resolution time (§5): what `performance.now()` reads.
pub(crate) fn perf_now(d: &mut Dom, cid: i32) -> f64 {
    let resolution = resolution(d, cid);
    coarsen(read(d, cid, true).hr_now(), resolution)
}
// …and what it reads as the answer to a fetch begun at its `start` comes: no earlier than the next tick, the realm's clock
// held there — the request went to another agent and back, which takes time, where the host's answer to it takes none of
// the script's. An entry's `responseEnd` read its `startTime` whenever the script between them ran within one tick.
pub(crate) fn perf_answered(d: &mut Dom, cid: i32, start: f64) -> f64 {
    let resolution = resolution(d, cid);
    let epoch = realm_state_now(d, cid).time_origin.expect("state_of takes one").epoch;
    // (…a quarter of a tick past it: a time since the epoch is no finer than a quarter of a microsecond)
    hold(d, cid, epoch + start + resolution * 1.25);
    perf_now(d, cid)
}
// …and what it reads to the host, which opens no turn of the agent's (a document's load reaching a step).
pub(crate) fn perf_seen(d: &mut Dom, cid: i32) -> f64 {
    let resolution = resolution(d, cid);
    coarsen(read(d, cid, false).hr_now(), resolution)
}
// The agent's clock now, as the host has it, in milliseconds: what the time a step of the host's took is told by.
pub(crate) fn agent_now(d: &mut Dom) -> f64 {
    d.agent_time.stands(d.arena.event_loop.clock, false).now()
}
// Realm `cid`'s document, made now by a navigation that took `took` ms — or longer, one that began at `since`
// (`navigationClock`): when that began on the realm's clock, its time origin that long ago at the least — HTML's time
// origin of a Window a navigation makes is its navigation's start, so its `Date` as much earlier there — or, a Window kept
// from the document before, where it was.
pub(crate) fn navigation_began(d: &mut Dom, cid: i32, took: f64, since: Option<f64>) -> f64 {
    let took = since.map_or(took, |since| took.max(navigation_now(d, cid) - since));
    let short = took - read(d, cid, false).hr_now();
    if short > 0.0 {
        let origin = realm_state_now(d, cid).time_origin.as_mut().expect("state_of takes one");
        // (…by whole milliseconds, the virtual clock's steps: its document's timeline's)
        origin.backdate(origin.clock - short.ceil());
    }
    (perf_seen(d, cid) - took).max(0.0)
}
// __dom.perfNow() -> the calling realm's current high resolution time. (…a fast call: `performance.now()`)
fn perf_now_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_double(perf_now(dom(scope), cid));
}
fn perf_now_fast(_receiver: v8::Local<v8::Value>, options: *mut v8::fast_api::FastApiCallbackOptions) -> f64 {
    crate::dom::fast_dom_mut(options).map_or(0.0, |(d, cid)| perf_now(d, cid))
}
const PERF_NOW_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(perf_now_fast as _, &NUMBER_FAST)];

// __dom.dateNow() -> what the calling realm's `Date.now()` reads: its time origin's `Date`, its host's offset and its high
// resolution time, in whole milliseconds — a time value, as ECMA-262's is. Read live, so one inside a timer's callback
// sees the instant the timer fired at, as `performance.now()` does: Backburner (Ember's runloop) stores its deadlines as
// `Date.now() + wait` and checks them on each `setTimeout`-driven tick, which a `Date` on the wall clock alone never
// caught up with. (…a fast call: `Date.now()`, `new Date()`)
fn date_now(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_double(date_of(read(dom(scope), cid, true)));
}
fn date_now_fast(_receiver: v8::Local<v8::Value>, options: *mut v8::fast_api::FastApiCallbackOptions) -> f64 {
    crate::dom::fast_dom_mut(options).map_or(0.0, |(d, cid)| date_of(read(d, cid, true)))
}
const DATE_NOW_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(date_now_fast as _, &NUMBER_FAST)];
// …the year of it where the machine is, to the host.
pub(crate) fn year(d: &mut Dom, cid: i32) -> u32 {
    let seconds = (date_of(read(d, cid, false)) / 1000.0).floor() as libc::time_t;
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&seconds, &mut local) };
    (local.tm_year + 1900).max(1) as u32
}
fn date_of(mut read: Read<'_>) -> f64 {
    let origin = read.epoch + read.travel;
    (origin + read.hr_now()).floor()
}

// __dom.realmTime() -> the calling realm's time, in milliseconds since the epoch, before its host's offset: its `Date`'s.
fn realm_time(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let mut read = read(dom(scope), cid, true);
    rv.set_double(read.epoch + read.hr_now());
}

// What a worker realm `cid` makes now begins its clock with (Browser#worker_spawn, worker_records.rs), `[at, date, shift,
// travel]` — the event loop's virtual time, a window's (null for a worker's realm:
// its window's clock, which the host reads), and the realm's time origin's reading of now, before any offset (its
// `Date`'s, a worker's on its window's clock); how far the agent's `Date` scale stands ahead of it (`agent_shift_of`);
// and the host's offset its time origin holds (`TimeOrigin::travel`). A read that opens the agent's script turn where
// `open` — a page's script's, `new Worker()`'s — and none for the host's, a service worker's its job makes between tasks.
pub(crate) fn worker_origin<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32, open: bool) -> v8::Local<'s, v8::Array> {
    let d = dom(scope);
    let virtual_now = d.arena.event_loop.clock;
    let mut read = read(d, cid, open);
    let (date, travel, worker) = (read.epoch + read.hr_now(), read.travel, read.clock.worker);
    let shift = agent_shift_of(d, cid);
    let at: v8::Local<'_, v8::Value> = if worker { v8::null(scope).into() } else { v8::Number::new(scope, virtual_now).into() };
    let items = [at, v8::Number::new(scope, date).into(), v8::Number::new(scope, shift).into(), v8::Number::new(scope, travel).into()];
    v8::Array::new_with_elements(scope, &items)
}
// __dom.workerOrigin() -> the calling realm's, for a worker its host makes.
fn worker_origin_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set(worker_origin(scope, cid, false).into());
}

// Realm `cid`'s own time, no hold of a message's in it (`Read::own`).
pub(crate) fn own_now(d: &mut Dom, cid: i32) -> f64 {
    read(d, cid, true).own()
}

// __dom.wireNow() -> the time a message the calling realm posts carries, which it lands no earlier than (workers.js
// `encodeMessage`): its `Date`'s, before any offset — a worker's on its window's clock, as its `Date` is — on the agent's
// scale (`agent_shift_of`).
fn wire_now(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let d = dom(scope);
    let mut read = read(d, cid, true);
    let now = read.epoch + read.hr_now();
    rv.set_double(now + agent_shift_of(d, cid));
}

// The clock a navigation is timed on that was offered to a service worker, in three places: its window's as it is offered
// (`navigationClock`) and as the worker's answer is back at it (`navigationAnswered`), the worker's as its fetch event is
// dispatched (`navigationDispatched`) and as it answers (`wireNow`) — one time, on the agent's scale (`agent_shift_of`),
// which the document's timing is then placed at (`navigation_began`). A page and a worker each read it in ticks from a time
// origin itself in ticks (`coarsen`), so what one agent hands the other comes HANDED_MS after, and the navigation's
// document is made NAVIGATION_MS after its response: `fetchStart` is past what the worker read as it activated and before
// what its handler reads, whatever the machine's speed (WPT navigation-timing-extended).
const HANDED_MS: f64 = 0.3;
// __dom.navigationClock() -> it now, for the host: no turn opened, none of the real time a script waits for the host in it.
fn navigation_clock(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_double(navigation_now(dom(scope), cid));
}
fn navigation_now(d: &mut Dom, cid: i32) -> f64 {
    let now = d.agent_time.stands_waiting(d.arena.event_loop.clock);
    let mut read = read_at(&mut d.arena, cid, now);
    let now = read.epoch + read.hr_now();
    now + agent_shift_of(d, cid)
}
// __dom.navigationDispatched(asked) -> it as a navigation offered at `asked` has its fetch event dispatched, the worker's
// clock held to it and past it for the handler.
fn navigation_dispatched(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let asked = args.get(0).number_value(scope).unwrap_or(0.0);
    let cid = realm_id(scope);
    let d = dom(scope);
    let at = navigation_now(d, cid).max(asked) + HANDED_MS;
    let shift = agent_shift_of(d, cid);
    hold(d, cid, at + HANDED_MS - shift);
    rv.set_double(at);
}
// __dom.navigationAnswered(at) — a navigation's window is told the answer that came at `at`: its clock held to when the
// document can be made of it.
fn navigation_answered(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(at) = args.get(0).number_value(scope) else { return };
    let cid = realm_id(scope);
    let d = dom(scope);
    let shift = agent_shift_of(d, cid);
    let now = d.agent_time.stands_waiting(d.arena.event_loop.clock);
    hold_at(d, cid, at + crate::navigation_timing::NAVIGATION_MS - shift, now);
}

// __dom.windowTimeHere() -> the window's time a worker stands at: the time it caught up with and the virtual time since,
// none of its scripts' (a window's own, its `Date`'s on its virtual clock) — what `spentSince` counts from.
fn window_time_here(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let d = dom(scope);
    let virtual_now = d.arena.event_loop.clock;
    let read = read(d, cid, false);
    rv.set_double(match read.clock.window.caught_up {
        None => read.epoch + virtual_now,
        Some((date, _, at_virtual)) => date + (virtual_now - at_virtual),
    });
}

// __dom.spentSince(base) -> how long a worker has been on its own since the window's time `base`: the time it reads — its
// scripts' among it, and where its timers held it, not its window's hold — past it. A length of time, on no window's
// `Date`: what a service worker's answer took, from when its request was due to be taken — its scripts' time on an
// earlier event among it — which lands on its client's clock from the client's own ask, whichever window's clock the
// worker runs on (sw-client.js).
fn spent_since(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let base = args.get(0).number_value(scope).unwrap_or(0.0);
    let cid = realm_id(scope);
    let read = read(dom(scope), cid, true);
    let own = read.clock.window.own(read.epoch, read.hr, read.ran);
    rv.set_double(own.max(read.epoch + read.held) - base);
}

// __dom.timeOrigin() -> the calling realm's time origin, in milliseconds since the epoch, with its host's offset: what
// `performance.timeOrigin` reads, coarsened as its `now()` is. (A read of the origin, which opens no turn.)
fn time_origin(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_double(origin_of(dom(scope), cid));
}
pub(crate) fn origin_of(d: &mut Dom, cid: i32) -> f64 {
    let resolution = resolution(d, cid);
    let read = read(d, cid, false);
    coarsen(read.epoch + read.travel, resolution)
}

// __dom.clockAtLeast(ms) — the agent's clock on to where the calling realm's reads `ms` at least, where it stands before
// it — the time a message from another agent was sent at, which it arrives no earlier than; the time a timer was set at and
// its timeout, which it runs no earlier than — held there (`Floor`), its virtual clock and its timers as they stand, until
// its own time passes it: the virtual clock's moves take up the lead, which is no lasting offset of its `Date` — the time a
// busy worker's answer brought was not then added to every later timer's reading. What a window's event loop schedules
// meanwhile counts from there (timers.rs `EventLoop::led`).
fn clock_at_least(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(ms) = args.get(0).number_value(scope) else { return };
    let cid = realm_id(scope);
    hold(dom(scope), cid, ms);
}
pub(crate) fn hold(d: &mut Dom, cid: i32, ms: f64) {
    let now = d.agent_time.stands(d.arena.event_loop.clock, false);
    hold_at(d, cid, ms, now);
}
fn hold_at(d: &mut Dom, cid: i32, ms: f64, now: Stands) {
    let led = led_to(d, cid, ms, now);
    let at = ms - state_of(&mut d.arena, cid, now).time_origin.expect("state_of takes one").agent_epoch();
    d.agent_time.held.raise(at, now.ran);
    if let Some(led) = led {
        d.arena.event_loop.led = d.arena.event_loop.led.max(led);
    }
}
// …and moved on by `ms` where it holds it: a script waited that long inside a synchronous call (timers.rs `clockBy`),
// which passes after the time the hold brought the clock to, as the script's own time does — a 300 ms synchronous request
// read 0 ms under a held clock, its server's time spent beneath the hold. (Nowhere above the agent's own time where it
// holds nothing: its own moves on with the virtual clock by as much.)
pub(crate) fn hold_on(d: &mut Dom, ms: f64) {
    d.agent_time.held.at += ms;
}
// …and the time on the virtual clock the event loop of a window's realm is led to then, in whole milliseconds, that clock's
// steps: a worker's is led nowhere (`Read::worker_lead`).
pub(crate) fn leads_to(d: &mut Dom, cid: i32, ms: f64) -> Option<f64> {
    let now = d.agent_time.stands(d.arena.event_loop.clock, false);
    led_to(d, cid, ms, now)
}
fn led_to(d: &mut Dom, cid: i32, ms: f64, now: Stands) -> Option<f64> {
    let clock = d.arena.event_loop.clock;
    let state = state_of(&mut d.arena, cid, now);
    let at = ms - state.time_origin.expect("state_of takes one").agent_epoch();
    (!state.clock.worker).then(|| clock + (at - now.own).floor())
}

// A timer of `timeout` ms set now in realm `cid` (timers.rs `timerAdd`): the time on the realm's clock it runs no earlier
// than — its `Date` now and its timeout — and how much later on the virtual clock it falls due, its timeout counted from
// the time its `Date` reads: by what its event loop is led ahead of that clock (timers.rs `EventLoop::led`; a worker's,
// `Read::worker_lead`). Due on the virtual clock alone, it ran with its clock lifted to that time, and so did every timer
// set from it: a page that took a service worker's 1 s answer read its `Date` 1 s ahead of its own time for good, and of
// its workers'.
pub(crate) fn timer_times(d: &mut Dom, cid: i32, timeout: f64) -> (f64, f64) {
    let mut read = read(d, cid, true);
    let at = read.epoch + read.hr_now() + timeout;
    let lead = if read.clock.worker { read.worker_lead() } else { d.arena.event_loop.now() - d.arena.event_loop.clock };
    (at, lead)
}
// …and the time on realm `cid`'s clock a task is queued at now (timers.rs `Timer::ready`), which opens no turn — none for a
// realm whose clock has yet to begin.
pub(crate) fn queued_at(d: &mut Dom, cid: i32) -> f64 {
    if d.arena.realm_state(cid).and_then(|s| s.time_origin).is_none() {
        return f64::INFINITY;
    }
    let mut read = read(d, cid, false);
    read.epoch + read.hr_now()
}

// __dom.caughtUp(date, ahead, held, idle) — a worker caught up with its window's own time `date`, `ahead` the virtual time
// its step is still to move it by, which `date` already stands for — moved by it now where it has nothing to run (`idle`)
// — and with where the window's clock is held, `held`. Both
// on the agent's `Date` scale, which the worker's own `Date` stands its anchor shift behind. Caught up before the move,
// which `date` stands for: moved first, the move ran on from the last catch-up's time, and a worker whose scripts had run
// past its window's held there a step further on for good — every answer of a service worker's after its 1 s one 100 ms
// late.
fn caught_up(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let date = args.get(0).number_value(scope).unwrap_or(0.0);
    let ahead = args.get(1).number_value(scope).unwrap_or(0.0);
    let held = args.get(2).number_value(scope).unwrap_or(0.0);
    let idle = args.get(3).is_true();
    let cid = realm_id(scope);
    let d = dom(scope);
    if held > 0.0 {
        let Read { ran, clock, .. } = read(d, cid, false);
        clock.window.held.raise(held - clock.window.anchor_shift, ran);
    }
    let virtual_now = d.arena.event_loop.clock;
    if date > 0.0 {
        let read = read(d, cid, true);
        let window = &mut read.clock.window;
        window.own(read.epoch, read.hr, read.ran);
        window.caught_up = Some((date - window.anchor_shift, read.hr + ahead, virtual_now + ahead));
    }
    if idle && ahead > 0.0 {
        crate::timers::move_clock(scope, virtual_now + ahead);
    }
}

// Realm `cid`'s own time as an event loop step leaves it, and where it is held (0 for nowhere ahead of it), on the
// agent's `Date` scale — what the time a worker reads runs on from, and what it is held at with it (`caughtUp`); and what
// a message from another window's clock is moved onto this one's by (window_mail.rs). It opens no turn: what runs next
// in the realm, if anything, is the next document's.
pub(crate) fn step_date(d: &mut Dom, cid: i32) -> (f64, f64) {
    let read = read(d, cid, false);
    let (own, held) = (read.epoch + read.hr, read.epoch + read.held);
    let shift = agent_shift_of(d, cid);
    (own + shift, if held > own { held + shift } else { 0.0 })
}
// __dom.clockEpochSet(ms, since, shift, travel) — the calling realm's time origin, which its `Date` reads as `ms`, was
// `since` ms of real time ago: a window's as the host boots its document (now), a worker's at the time it was made, its
// start since then — the script fetched, the isolate made — the first of its high resolution time, as a browser's worker
// reads a time past its origin from its first statement — with its host's offset `travel` (`TimeOrigin`). Its clock
// begins again there, where the agent's is held if it is; `shift`, a worker's, how far the agent's `Date` scale stood ahead
// of its maker's `Date` (`WorkerClock::anchor_shift`).
fn clock_epoch_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let epoch = args.get(0).number_value(scope).filter(|t| t.is_finite());
    let since = args.get(1).number_value(scope).filter(|t| t.is_finite() && *t > 0.0).unwrap_or(0.0);
    let shift = args.get(2).number_value(scope).filter(|t| t.is_finite()).unwrap_or(0.0);
    let travel = args.get(3).number_value(scope).filter(|t| t.is_finite()).unwrap_or(0.0);
    let cid = realm_id(scope);
    let d = dom(scope);
    let clock = d.arena.event_loop.clock;
    let now = d.agent_time.stands(clock, false);
    let arena = &mut d.arena;
    if let Some(epoch) = epoch {
        let origin = TimeOrigin::taken(epoch, arena.event_loop.now(), now.now() - since, travel);
        arena.event_loop.agent_epoch.get_or_insert(origin.agent_epoch());
        arena.enter(cid).time_origin = Some(origin);
    }
    state_of(arena, cid, now).clock.window = WorkerClock { anchor_shift: shift, ..WorkerClock::default() };
}

// __dom.clockWorkerRealm() — the calling realm is a worker's, its scope installed (workers.js): its clock reads its
// window's (`WorkerClock`).
fn clock_worker_realm(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    realm_state_now(dom(scope), cid).clock.worker = true;
}

// __dom.timeTravelSet(ms) — the calling realm's time origin holds the host's offset `ms`: a window's realm, its document
// loading, whatever it took from its main realm as it was made (`TimeOrigin`). No other realm's moves.
fn time_travel_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let ms = args.get(0).number_value(scope).filter(|t| t.is_finite()).unwrap_or(0.0);
    let cid = realm_id(scope);
    if let Some(origin) = realm_state_now(dom(scope), cid).time_origin.as_mut() {
        origin.travel = ms;
    }
}

// __dom.timeTravelFrom(realm) — the calling realm's time origin holds the host's offset realm `realm`'s does: a frame's its
// parent's, as it is made, a frame of a pop-up that took an offset of its own reading the pop-up's and not the page's.
fn time_travel_from(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let from = args.get(0).int32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let d = dom(scope);
    let Some(travel) = d.arena.realm_state(from).and_then(|s| s.time_origin).map(|o| o.travel) else { return };
    if let Some(origin) = realm_state_now(d, cid).time_origin.as_mut() {
        origin.travel = travel;
    }
}

// __dom.agentWait(begins, whole) — a script of the calling agent's begins to wait inside a synchronous host call (true),
// or has done (false): as much of the wait's real time as the event loop's virtual clock moved meanwhile — a server's
// sleep the host moved it by, a worker's answer — is none of the script time, the virtual clock showing it; all of it,
// `whole`: a wait on another agent, whose answer brings the model time it took (sw-client.js).
fn agent_wait(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let begins = args.get(0).is_true();
    let whole = args.get(1).is_true();
    let at = Instant::now();
    let d = dom(scope);
    let clock = d.arena.event_loop.clock;
    let time = &mut d.agent_time;
    if begins {
        time.begin_wait(at, clock);
    } else {
        time.end_wait(at, clock, whole);
    }
}
impl AgentTime {
    fn begin_wait(&mut self, at: Instant, clock: f64) {
        if self.waits.is_empty() {
            self.wait_began = Some(at);
        }
        self.waits.push((clock, crate::unload_walks::next_mark(), at));
    }
    // (…a nested one none of the script's — a wait on another agent, a script's fetch — its real time taken out with the
    // outermost's: one inside a parser-blocking fetch whose server's sleep ran the event loop counted as script time else)
    fn end_wait(&mut self, at: Instant, clock: f64, whole: bool) {
        let ended = self.waits.pop();
        if !self.waits.is_empty() {
            if let (true, Some((_, _, began))) = (whole, ended) {
                self.excused += at.saturating_duration_since(began).as_secs_f64() * 1000.0;
            }
            return;
        }
        let excused = std::mem::take(&mut self.excused);
        let moved = ended.map_or(0.0, |(began, _, _)| if whole { f64::MAX } else { clock - began + excused });
        let moved = if moved.is_finite() && moved > 0.0 { moved } else { 0.0 };
        let (Some(began), Some(open)) = (self.wait_began.take(), self.open) else { return };
        let waited = at.saturating_duration_since(began.max(open));
        let cut = std::time::Duration::from_secs_f64((moved / 1000.0).min(waited.as_secs_f64()));
        self.open = Some(open + cut);
    }
}

// __dom.agentExcuse(ms) — `ms` of the real time just past none of the calling agent's script time: a server's sleeps the
// host counted rather than ran on the event loop, in a fetch whose work is the page's time (a parser-blocking script's,
// Browser#script_fetch_start's `excuse`, or the network fall-through of one a service worker let through:
// Browser#planned_external_asset), which the virtual clock shows as far as it shows them at all.
fn agent_excuse(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let ms = args.get(0).number_value(scope).filter(|ms| ms.is_finite() && *ms > 0.0).unwrap_or(0.0);
    excuse(dom(scope), ms);
}
pub(crate) fn excuse(d: &mut Dom, ms: f64) {
    d.agent_time.excuse(ms, Instant::now());
}
impl AgentTime {
    fn excuse(&mut self, ms: f64, at: Instant) {
        if ms <= 0.0 {
            return;
        }
        if !self.waits.is_empty() {
            self.excused += ms;
            return;
        }
        if let Some(open) = self.open {
            let cut = std::time::Duration::from_secs_f64(ms / 1000.0).min(at.saturating_duration_since(open));
            self.open = Some(open + cut);
        }
    }
}

// __dom.agentIdle() — the calling agent's event loop step is over: a turn still open closes, whether or not a checkpoint
// completed after it (a realm's queue let go of undrained, a context reset). (Not a step the host runs inside a script's
// synchronous wait — a server's sleep it moves the clock by — whose turn the wait's end takes what the clock showed out
// of: `agentWait`.)
fn agent_idle(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let time = &mut dom(scope).agent_time;
    if time.waits.is_empty() {
        time.close(Instant::now());
    }
}


// ── The window's clock, for the host ─────────────────────────────────────────────────────────────────────────────────
// What a window's event loop's clock read as it last told the host — at each move of it (timers.rs `move_clock`) and as
// each step ends (`clockPublish`) — for any thread of the host to read: a worker's, whose clock follows its window's
// (Browser#run_worker), as much as the window's own. Its virtual time; its main realm's own time then, its `Date`'s before
// any offset, on the agent's `Date` scale (`step_date`) — none (0) from a document's start until a step of it ends,
// carried on with each move of the clock since — and where that is held (0 for nowhere ahead of it). One lock: a worker
// catching up reads the three as one step of the window's left them, not the time of one with the `Date` of the last.
#[derive(Clone, Copy, Default)]
struct Told {
    now: f64,
    date: f64,
    held: f64,
}

// …and, beside it, the host's clock's offset off the real one (a test's `travel_to`) as the host last took it for one of
// the window's documents (`TimeOrigin::travel`): the host's time as it read it, in seconds, and the offset.
pub(crate) struct WindowClock {
    id: u64,
    told: Mutex<Told>,
    travel: Mutex<Option<(f64, f64)>>,
}

impl WindowClock {
    fn told(&self) -> MutexGuard<'_, Told> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }
    // The clock moved on to `to` (timers.rs `move_clock`): its main realm's `Date` on with it.
    pub(crate) fn moved(&self, to: f64) {
        let mut told = self.told();
        if told.date > 0.0 {
            told.date += to - told.now;
        }
        told.now = to;
    }
}

#[derive(Default)]
struct Clocks {
    next: u64,
    of: FxHashMap<u64, Weak<WindowClock>>,
}
static CLOCKS: LazyLock<Mutex<Clocks>> = LazyLock::new(Default::default);
fn clocks() -> MutexGuard<'static, Clocks> {
    CLOCKS.lock().unwrap_or_else(PoisonError::into_inner)
}

// __dom.clockTell(id) — the isolate's event loop tells its clock to the host's window clock of number `id`
// (`WindowClock#id`), from now: its virtual time as it stands, no `Date` of the new document's until a step of it ends.
fn clock_tell(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).number_value(scope).map_or(0, |n| n as u64);
    let event_loop = &mut dom(scope).arena.event_loop;
    if event_loop.told.as_ref().is_none_or(|c| c.id != id) {
        event_loop.told = clocks().of.get(&id).and_then(Weak::upgrade);
    }
    if let Some(clock) = &event_loop.told {
        *clock.told() = Told { now: event_loop.clock, ..Told::default() };
    }
}

// __dom.clockPublish() — an event loop step is over: what its clock reads told the host, where it has a window clock
// (`clockTell`) — the calling realm's own time as the step leaves it, and where it is held (`step_date`).
fn clock_publish(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let d = dom(scope);
    let (date, held) = step_date(d, cid);
    if let Some(clock) = &d.arena.event_loop.told {
        *clock.told() = Told { now: d.arena.event_loop.clock, date, held };
    }
}

// How far apart two reads of a host's clock travelling at real time may put its offset and still be the one offset.
const TRAVEL_JITTER_MS: f64 = 100.0;

#[magnus::wrap(class = "Capybara::Simulated::Native::WindowClock", free_immediately)]
pub(crate) struct HostWindowClock(Arc<WindowClock>);
impl HostWindowClock {
    // .new — a window's, which its isolate is told of (`clockTell`).
    fn new() -> Self {
        let mut reg = clocks();
        reg.next += 1;
        let clock = Arc::new(WindowClock { id: reg.next, told: Mutex::default(), travel: Mutex::default() });
        // (…the clocks of windows gone since let go of, as one is made)
        reg.of.retain(|_, c| c.strong_count() > 0);
        reg.of.insert(clock.id, Arc::downgrade(&clock));
        HostWindowClock(clock)
    }
    fn id(&self) -> u64 {
        self.0.id
    }
    // #now -> the window's virtual time, as its event loop last told it.
    fn now(&self) -> f64 {
        self.0.told().now
    }
    // #date -> its main realm's own time as its last step left it, on the agent's `Date` scale (0 for none since its
    // document began).
    fn date(&self) -> f64 {
        self.0.told().date
    }
    // #catch_up(to) -> `[date, held]`: what a worker catching up with the window at its time `to` takes (agent_clock.rs
    // `caughtUp`) — the window's `Date` where `to` is its time now (0 else), and where that is held.
    fn catch_up(&self, to: f64) -> (f64, f64) {
        let told = *self.0.told();
        (if to == told.now { told.date } else { 0.0 }, told.held)
    }
    // #document_begins — a new document of the window's: its `Date` none until a step of it ends (V8Runtime#rebuild_ctx).
    fn document_begins(&self) {
        let mut told = self.0.told();
        told.date = 0.0;
        told.held = 0.0;
    }
    // #travel_taken(host, real_ms) -> how far the host's clock (`host`, its `Time.now` in seconds, which a test's
    // `travel_to` moves) stands off the real one (`real_ms`, the same read a document's time origin is taken from), in
    // milliseconds: what a window's document's time origin holds as the host boots it (`TimeOrigin::travel`). (Read apart,
    // the work between them — the realm's rebuild, tens of ms under load — set the page's `Date` that far behind the
    // host's clock.) Fractional, as the epoch it is added to is: `Date` floors their sum once (`date_now`) — the offset
    // truncated to whole milliseconds first read up to 1 ms below a frozen time's own millisecond.
    fn travel_taken(&self, host: f64, real_ms: f64) -> f64 {
        let offset = host * 1000.0 - real_ms;
        *self.travel() = Some((host, offset));
        offset
    }
    // #travel_kept(host, real_ms) -> …and what a document this isolate loads into a window the page opened holds, beside a
    // live opener whose `Date` the offset was taken for: that same offset, for as long as the host's clock has not moved —
    // a frozen `Time.now` reads the same, and the offset only shrinks with real time, which read afresh put a pop-up a
    // second behind its opener; a clock travelling at real time reads the same offset, but for the jitter of the two reads
    // (`TRAVEL_JITTER_MS`) — and a new one where it has (a `travel_back`, another `travel_to`): the document's `Date` what
    // its server just rendered it with.
    fn travel_kept(&self, host: f64, real_ms: f64) -> f64 {
        let offset = host * 1000.0 - real_ms;
        let mut travel = self.travel();
        let kept = travel.filter(|&(sample, was)| host == sample || (offset - was).abs() <= TRAVEL_JITTER_MS).map(|(_, was)| was);
        let offset = kept.unwrap_or(offset);
        *travel = Some((host, offset));
        offset
    }
    fn travel(&self) -> MutexGuard<'_, Option<(f64, f64)>> {
        self.0.travel.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
pub(crate) fn define(native: magnus::RModule, ruby: &magnus::Ruby) -> Result<(), magnus::Error> {
    use magnus::{function, method, Module, Object};
    let class = native.define_class("WindowClock", ruby.class_object())?;
    class.define_singleton_method("new", function!(HostWindowClock::new, 0))?;
    class.define_method("id", method!(HostWindowClock::id, 0))?;
    class.define_method("now", method!(HostWindowClock::now, 0))?;
    class.define_method("date", method!(HostWindowClock::date, 0))?;
    class.define_method("catch_up", method!(HostWindowClock::catch_up, 1))?;
    class.define_method("document_begins", method!(HostWindowClock::document_begins, 0))?;
    class.define_method("travel_taken", method!(HostWindowClock::travel_taken, 2))?;
    class.define_method("travel_kept", method!(HostWindowClock::travel_kept, 2))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unload_walks::{last_mark, next_mark};

    // A wait none of the script's nested in one the clock moved by part of: its real time no script time either.
    #[test]
    fn a_nested_whole_wait_is_no_script_time() {
        let start = Instant::now();
        let mut time = AgentTime { open: Some(start), ..Default::default() };
        let ms = |n: u64| start + std::time::Duration::from_millis(n);
        time.begin_wait(ms(0), 0.0);
        time.begin_wait(ms(10), 5.0);
        time.end_wait(ms(60), 5.0, true);
        time.end_wait(ms(70), 20.0, false);
        // 70 ms waited: 20 the clock moved, 50 the nested whole wait — none of it script time.
        assert!((time.now(ms(70)) - 0.0).abs() < 1e-6, "{}", time.now(ms(70)));
        // …and without the nested one, only what the clock moved is cut.
        let mut plain = AgentTime { open: Some(start), ..Default::default() };
        plain.begin_wait(ms(0), 0.0);
        plain.end_wait(ms(70), 20.0, false);
        assert!((plain.now(ms(70)) - 50.0).abs() < 1e-6, "{}", plain.now(ms(70)));
    }

    // Real time excused outright is no script time, but never more than has passed since the turn opened.
    #[test]
    fn excused_real_time_is_no_script_time() {
        let start = Instant::now();
        let ms = |n: u64| start + std::time::Duration::from_millis(n);
        let mut time = AgentTime { open: Some(start), ..Default::default() };
        time.excuse(30.0, ms(40));
        assert!((time.now(ms(40)) - 10.0).abs() < 1e-6, "{}", time.now(ms(40)));
        time.excuse(500.0, ms(50));
        assert!(time.now(ms(50)).abs() < 1e-6, "{}", time.now(ms(50)));
    }

    // The window's `Date` goes on with each move of its clock, but none before a step of its document has told one; a worker
    // catching up takes it at the window's time now alone.
    #[test]
    fn a_window_clock_carries_its_date_with_its_moves() {
        let clock = HostWindowClock::new();
        clock.0.moved(50.0);
        assert_eq!((clock.now(), clock.date()), (50.0, 0.0));
        *clock.0.told() = Told { now: 100.0, date: 1_000.0, held: 1_200.0 };
        clock.0.moved(130.0);
        assert_eq!((clock.now(), clock.date()), (130.0, 1_030.0));
        assert_eq!(clock.catch_up(130.0), (1_030.0, 1_200.0));
        assert_eq!(clock.catch_up(120.0), (0.0, 1_200.0));
        clock.document_begins();
        assert_eq!((clock.now(), clock.catch_up(130.0)), (130.0, (0.0, 0.0)));
    }

    // A pop-up's document keeps its opener's offset while the host's clock has not moved — frozen, or travelling at real
    // time within the jitter of two reads — and takes a new one where it has.
    #[test]
    fn a_window_clock_keeps_its_travel_offset_until_the_host_clock_moves() {
        let clock = HostWindowClock::new();
        assert_eq!(clock.travel_kept(1_000.0, 900_000.0), 100_000.0);
        assert_eq!(clock.travel_taken(2_000.0, 1_000_000.0), 1_000_000.0);
        // (…frozen: the same host time, read later)
        assert_eq!(clock.travel_kept(2_000.0, 1_005_000.0), 1_000_000.0);
        // (…travelling at real time, 50 ms of jitter)
        assert_eq!(clock.travel_kept(2_010.0, 1_010_050.0), 1_000_000.0);
        // (…moved: a `travel_back`)
        assert_eq!(clock.travel_kept(1_020.0, 1_020_000.0), 0.0);
    }

    // A failed entry ends the waits begun since it was made, not one an outer entry began and is still inside.
    #[test]
    fn a_failed_entry_ends_only_its_own_waits() {
        let mut time = AgentTime::default();
        let first = next_mark();
        time.waits.push((0.0, first, Instant::now()));
        time.wait_began = Some(Instant::now());
        let mark = last_mark();
        time.waits.push((10.0, next_mark(), Instant::now()));
        time.waits.push((20.0, next_mark(), Instant::now()));
        assert_eq!(time.end_waits_since(mark), 2);
        assert_eq!(time.waits.len(), 1);
        assert!(time.wait_began.is_some());
        assert_eq!(time.end_waits_since(mark), 0);
        assert_eq!(time.end_waits_since(first.wrapping_sub(1)), 1);
        assert!(time.waits.is_empty() && time.wait_began.is_none());
    }
}
