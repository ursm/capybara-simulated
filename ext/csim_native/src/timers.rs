// A realm's timers (HTML "map of active timers", §8.6) and the tasks the platform queues on the same list: each its
// handler — a function, or a string run as a script — with its arguments, when it falls due on the agent's virtual
// clock, and the period it repeats at. They run in the order they fall due, and those due at once in the order they
// were scheduled — an interval keeps its place among them as it repeats. The bindings run each as its turn comes
// (timers.js `runTask`), moving the clock (`EventLoop::clock`) to when it falls due.
//
// The lists are the realms', the event loop running them the agent's (`EventLoop`): HTML gives a similar-origin window
// agent ONE event loop, which every window realm of it queues its tasks on — the page's, its frames' and theirs, and the
// windows it opened in this isolate. A step takes the task due first of all of theirs (`agentNext`), and those due at
// once in the order they were queued, whichever realm queued them: the sequence is the agent's (`EventLoop::seq`).
//
// And its animation frame callbacks (`frames`), which the rendering update runs (timers.js `runRenderPhase`): each a
// function, run in the order requested, a frame's taken as it begins. And its idle request callbacks (`idle`), which
// an idle period runs (timers.js `runIdlePeriod`), as the event loop has nothing due.
//
// A page's timer is named by a positive id, its realm's own, as `setTimeout` returns one; a task the platform queues by
// a negative key, the isolate's (`TaskKeys`) — no page clearing every id it can count to clears the platform's work,
// and a task cancelled from another realm's code (a toggle task a frame's prototype cancels) is the one it names.

use std::collections::{BTreeSet, HashMap};
use rustc_hash::FxHashMap;

use crate::dom::{dom, realm_id, register, RealmArena};

struct Timer {
    due: f64,
    turn: u8,
    seq: u64,
    handler: v8::Global<v8::Value>,
    args: Option<v8::Global<v8::Value>>,
    // The timeout a repeating timer is scheduled again with (HTML: the timer initialization steps run again).
    period: Option<f64>,
    // Its task's timer nesting level (HTML §8.6): one more than that of the timer task it was scheduled in, 0 outside one.
    nesting: u32,
    // The time on its realm's clock it is to run at — the time it was set at and its timeout, its realm's `Date` then, a
    // repeating one's next run counted from the time it runs (`timerNext`); the time it was queued at, for no timeout —
    // which a crossing sent later waits for (`turn_due`). None (infinite) for a crossing queue's turn.
    ready: f64,
    // Whether its realm's clock is held on to that as it runs, which it runs no earlier than. Due on the virtual clock,
    // which the realm's clock may stand ahead of while it is held (agent_clock.rs `clockAtLeast`) — a worker's
    // whose scripts ran longer than its window's step, a page a busy worker's answer brought on — a `setTimeout(…, 50)` set
    // then fell due as the virtual clock reached it, 50 ms behind: it runs with its realm's clock held on to that time,
    // its virtual clock and its due times as they stand (HTML timer initialization). Where another agent's time held the
    // clock, it falls due that much later on the virtual clock instead (agent_clock.rs `timer_times`); where a worker's own
    // scripts did, not: a service worker's `setTimeout(…, 2000)` set as its 1 s computation ended falls due 2 s later on
    // the virtual clock and runs with its `Date` 3 s on — its answer, which carries that time, landing on the page 3 s on
    // all the same (sw-client.js). Not one with no timeout; nor a crossing queue's turn: due with a timer, not on to its
    // delay past a clock held ahead as it runs, which moved the realm's time on by the wait.
    held: bool,
}

// HTML §8.6 timer initialization steps 5-7: a timer scheduled in a timer task whose nesting level is past 5, with a
// timeout under 4 ms, falls due in 4.
const NESTING_CLAMP_LEVEL: u32 = 5;
const NESTING_CLAMP_MS: f64 = 4.0;
fn clamped(timeout: f64, nesting: u32) -> f64 {
    if nesting > NESTING_CLAMP_LEVEL && timeout < NESTING_CLAMP_MS { NESTING_CLAMP_MS } else { timeout }
}

#[derive(Default)]
pub(crate) struct Timers {
    by_key: FxHashMap<i64, Timer>,
    // The keys in the order they run: by when they are due, then by their turn (`AHEAD` before `IN_TURN`), then by when
    // they were scheduled.
    order: BTreeSet<(Due, u8, u64, i64)>,
    // …and those keys by the time each is to run at (`Timer::ready`), kept from the first crossing that asks on (`ready_by`):
    // a page with no worker makes none.
    by_ready: Option<BTreeSet<(Due, i64)>>,
    last_id: i64,
    // Its animation frame callbacks (HTML "map of animation frame callbacks"), by the id `requestAnimationFrame` gave
    // each, in the order they were requested — and those of the frame being run, taken as it began (one requested by
    // a callback of it runs in the next), each as its turn comes, which a cancel by an earlier one still reaches.
    frames: std::collections::VecDeque<(u32, v8::Global<v8::Value>)>,
    running: std::collections::VecDeque<(u32, v8::Global<v8::Value>)>,
    last_frame: u32,
    // Whether the focus fixup is owed a rendering update (`owe_focus_fixup`): a focused element may have stopped being
    // focusable, which the realm keeps stepping for until its next update's `RENDER_FOCUS_FIXUP` has run.
    focus_fixup_owed: bool,
    // The OffscreenCanvases that drew since a rendering update last pushed their bitmaps to the `<canvas>` elements that show
    // them (canvas_state.rs `Shown`), which its next one does.
    canvases_owed: Vec<v8::Global<v8::Object>>,
    // The repeating timer whose task is running now, with when it ran: scheduled again as its task ends (`end_task`),
    // after whatever its handler scheduled.
    repeating: Option<(i64, f64)>,
    // Its idle request callbacks (requestIdleCallback §5.2), by the handle each was given: those requested since the last
    // idle period began (its "list of idle request callbacks"), those an idle period made runnable and has yet to run
    // ("list of runnable idle callbacks"), each in order — and when the idle period running began, on the
    // clock and in the agent's script time.
    idle: std::collections::VecDeque<IdleRequest>,
    runnable: std::collections::VecDeque<IdleRequest>,
    last_idle: u32,
    idle_began: (f64, f64),
    // Whether a task of the realm's is running (`timerNext` to `timerTaskEnd`): one that disposes the realm's own context
    // — a frame's script removing its own iframe — leaves its networking tasks to run on to the end of the step it is
    // in, the request it sent failing as the step runs on (WPT xhr/open-url-multi-window-4), the list going as it ends
    // (`EventLoop::steps`). A frame another realm's task removes runs nothing more, as in a browser.
    in_task: bool,
    // …and the platform tasks of a source of their own (`Source`), by key: none, most of them.
    sources: FxHashMap<i64, Source>,
    // The place in the event loop's sequence kept for this document's load as a frame's load, which delays it, began to
    // fire (`keep_load_place_for`) — with the event loop's clock then, its for as long as that stands: where that load
    // lets this one go, its task is queued there (`LOAD`) — after the tasks queued before the frame's load, before what
    // its handlers and its container's queue. HTML queues a load as a task and leaves the event loop the choice among
    // its task sources; Chrome and Firefox fire a parent's load in the task of the frame's, so a zero timer a handler
    // of the frame's load or of its container's set, and a message one posted, come after it (rvw `N01`, `N03`, `N05`:
    // `top-load, top-t0, f-t0`; `top-load, pm`) — and after the whole chain of them, a frame's in a frame's: this
    // document's own load, firing at that instant in whichever task, keeps the same place for its parent's in turn
    // (`keep_load_place_for`; `Q02`, `T05`: `n2-load, n1-load, top-load, t0…`). Kept for the one document the frame's
    // delays, so no other's load let go meanwhile takes it; the earliest its frames' loads of the instant kept (`Q01`,
    // two frames built in one task: `f-load, g-load, top-load`, then their timers — Chrome's order, where Firefox runs
    // the first frame's timers before the second's load; `T05`, a chain's beside a leaf's); and no longer once the
    // clock moves on — a load an image let go later is queued as any task is.
    load_place: Option<(f64, u64)>,
}

// The source of a platform task the event loop treats apart (`timerAdd`'s `source`): a crossing queue's turn (timers.js
// `runCrossings`), which another realm's turn does not wait behind; a request's (xhr.js), which runs on with the step
// its own realm's task disposed its context in — a message it posted to itself does not, its document no longer fully
// active (Chrome and Firefox: a frame posting to itself and removing itself hears nothing); or what goes on once a
// response is in (`BEHIND`): a navigation's, an inserted script's fetch's.
// (…code 4, `SPECULATIVE`, a response alike — a fetch the parser began as it scanned ahead of what it parsed: script_fetch.rs
// — whose turn is the parse's, queued as it began: `timer_add`)
// (…code 6, `UNFETCHED`, a response alike, of a navigation that fetches nothing — a `srcdoc`'s — ahead of those a network
// gives: `UNFETCHED_TURN`)
// (…code 5, `LOAD`, no source apart but a place: the task of a document's load that a frame's load let go, in the place
// kept for it as that load began to fire — `Timers::load_place`)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Turn,
    Network,
    Response,
}
const TURN: i32 = 1;
const NETWORK: i32 = 2;
pub(crate) const RESPONSE: i32 = 3;
const SPECULATIVE: i32 = 4;
const LOAD: i32 = 5;
pub(crate) const UNFETCHED: i32 = 6;
const SPECULATIVE_PLACES: u64 = 4096;
impl Source {
    fn of(code: i32) -> Option<Source> {
        match code {
            TURN => Some(Source::Turn),
            NETWORK => Some(Source::Network),
            RESPONSE | SPECULATIVE | UNFETCHED => Some(Source::Response),
            _ => None,
        }
    }
}

// The agent's event loop (HTML §8.1.7): its virtual clock — the time it has reached, in milliseconds, which its steps
// move (`move_clock`) and every window realm of the agent reads and schedules on (agent_clock.rs reads it for
// `Date` and `performance.now()`), one clock where each realm had one of its own: a frame's ran a step behind its
// parent's and its timers fell due a step late, in a batch after the parent's — and the sequence its tasks were queued
// in, across the realms' lists, which orders those due at once. And, for each step under way (`agentStep`), the realms
// whose contexts a task of their own disposed during it, which run on to its end (`Timers::in_task`).
#[derive(Default)]
pub(crate) struct EventLoop {
    pub(crate) clock: f64,
    // Where another agent's message holds its agent ahead of it, on it — its time as that message's came, that much on: what
    // is scheduled meanwhile is scheduled from there (`now`), a timer, an animation frame and an animation alike, in the
    // order a browser's fall due, whose clocks all went on while the sender was busy.
    pub(crate) led: f64,
    // …and the time from which no frame has passed under it: where the animations waiting on one were last started as it
    // was led past one (`passes_frame`).
    framed: f64,
    // The agent's `Date` scale — what its first document's `Date` read at clock 0 and no script time, which runs on with
    // the clock and the script time whatever document comes after (agent_clock.rs `agent_shift_of`): the time every message
    // that leaves the agent carries.
    pub(crate) agent_epoch: Option<f64>,
    seq: u64,
    // …and that of the tasks queued to run next (`queue_next`), all ahead of it (`IN_SEQUENCE`).
    next: u64,
    // The tasks it has taken, and the `BEHIND` ones queued — their realm, their key — each with that count as it last was
    // not due, what its wait is counted from (one gone with its realm found out by the next `step_past_behind`).
    tasks_run: u64,
    behind: Vec<(u64, i32, i64)>,
    steps: Vec<Vec<i32>>,
    // The nesting level of the timer task running now — none where the task running is none of a timer's (a platform
    // task, an animation frame, a script the host runs) — which a timer it schedules nests in (`timerNext`,
    // `timerTaskEnd`): the event loop's, whichever realm's timer it is and whichever realm's `setTimeout` is called
    // (HTML timer initialization steps 5: "the surrounding agent's event loop's currently running task"; Firefox — a
    // chain alternating the page's and a frame's `setTimeout` clamps to 4 ms; Chrome's per realm does not).
    task_nesting: Option<u32>,
    // The task due first of all its realms' (`agent_first`), as last found — none until asked again after its lists or its
    // realms change (`changed`): a pick reads it twice, and with forty frames the walk over them was a fifth of a step.
    first: std::cell::Cell<Option<Option<((Due, u8, u64, i64), i32)>>>,
    // The settle generation of each realm as last read (`agentSettleGen`), and those of the realms since gone from it, or
    // begun anew, summed: what a realm's leaving adds rather than takes from the event loop's.
    settle_seen: FxHashMap<i32, u32>,
    settle_retired: u64,
    // When its last rendering update ran (`renderBegins`) — none since its main realm's context, which its steps run
    // in, was made (`install`).
    rendered: Option<f64>,
    // The rendering updates under way, the one begun last on top (`renderBegins`).
    renders: Vec<RenderUpdate>,
    // Whether workers follow the window's clock (`clockFollow`) — none since its main realm's context was made, as for
    // `rendered`.
    followed: bool,
    // The host's window clock it tells each move of its clock and the end of each step (agent_clock.rs `WindowClock`),
    // which any of the host's threads reads — a worker's following it: the isolate's, kept across its main realm's
    // contexts, which the host tells it again (`clockTell`).
    pub(crate) told: Option<std::sync::Arc<crate::agent_clock::WindowClock>>,
    // Whether the host is told the event loop has work (its `setTimersActive`, which `Driver#wait?` reads): told as the
    // first of it comes (`wake`) and as the last of it goes (`idle`) — and held as it is, told nothing, while a keyboard
    // gesture runs the event loop between its tasks (`timersHold`, form-fields.js `play`): each key's task queues the next
    // turn's work, which would have it told twice a key.
    active: bool,
    held: bool,
    // Whether a task of the step running asked a worker something it answers on its own event loop (`workerAsk`), which
    // the step ends at for the host to run the worker to now (timers.js `runLoopStepBody`).
    asked: bool,
}

// Where the event loop's sequence begins, past the tasks queued to run next.
const IN_SEQUENCE: u64 = 1 << 40;

impl EventLoop {
    // The time what it schedules now counts from: its clock's, or where it is led to (`led`).
    pub(crate) fn now(&self) -> f64 {
        self.clock.max(self.led)
    }
    // Whether a step of it is under way (`agentStep`).
    pub(crate) fn stepping(&self) -> bool {
        !self.steps.is_empty()
    }
    // The places in its sequence a parse that begins now keeps for the responses its preload scanner's fetches will
    // bring (`SPECULATIVE`), each after the tasks queued by now and before any queued from now on — as many as
    // `SPECULATIVE_PLACES`, past which they are queued as any task is (script_fetch.rs `parserBegins`).
    pub(crate) fn reserve_speculative(&mut self) -> std::ops::Range<u64> {
        let from = self.seq.max(IN_SEQUENCE) + 1;
        self.seq = from + SPECULATIVE_PLACES - 1;
        from..self.seq + 1
    }
    // A realm's list, or the realms, changed: the task due first is to be found again.
    pub(crate) fn changed(&self) {
        self.first.set(None);
    }
    fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.max(IN_SEQUENCE) + 1;
        self.seq
    }
}

// The isolate's task keys: the last one handed out, and the realm each live one is of; and the realms whose contexts
// are disposed, which take no timer from then on but in a step still running (code of theirs a page still calls — a
// `setTimeout` it kept, a frame's function after its iframe is removed — would pin their global for good).
#[derive(Default)]
pub(crate) struct TaskKeys {
    last: i64,
    realms: FxHashMap<i64, i32>,
    pub(crate) discarded: rustc_hash::FxHashSet<i32>,
}

// How many ms after `clock` a task that is to run no sooner than `due_at` is queued to: the least whole number — a timeout is
// one, its fraction dropped (timers.js `toTimerDelay`) — which leaves it due no sooner for the rounding of the sum either, so
// two waiting for one time from two are due in the order they were queued, or as it came.
pub(crate) fn whole_ms_until(clock: f64, due_at: f64) -> f64 {
    let mut ms = (due_at - clock).max(0.0).floor();
    while clock + ms < due_at {
        ms += 1.0;
    }
    ms
}

// A due time, ordered as the number it is — `total_cmp`, which every comparison of it goes through.
#[derive(Clone, Copy)]
struct Due(f64);
impl PartialEq for Due {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Due {}
impl PartialOrd for Due {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Due {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

// A task's turn among those due at once — HTML leaves the choice among task sources to the event loop, so this is how it
// chooses: in the order scheduled (`IN_TURN`) — every timer, every message, most tasks — or ahead of them (`AHEAD`): a
// one-shot task of "the end" of a window's own document, queued once: its DOMContentLoaded, and its load where nothing
// delays it. Measured 2026-11-01 (Chrome 156, Firefox 159): both fire DOMContentLoaded before a zero timer and a message
// the parse queued where the parse ends at once, and the load that nothing delays before such a message (Chrome before
// the timer too, `dcl, load, msg, t0`; Firefox after it); where the parse waits on a slow external script Chrome runs the
// timer and the message first (`t0, msg, dcl`). No turn starves: an `AHEAD` task is one of a document's two, never
// queued again by what runs. Or behind them (`BEHIND`), whichever realm's they are and whenever they were queued: what
// a frame's navigation goes on with once the steps HTML "navigate" runs at once are done — its document asked and left,
// the response in — which HTML runs in parallel with the event loop, a network's time away from the task that began it.
// A zero timer queued after the `src` set comes first, and the chain it starts, until its nesting clamp moves it past
// this instant (`old-t30 P0 old-pagehide`; Chrome `c0 … c4` before the pagehide, Firefox `c0 c1 c2`). So does a script a
// script inserted, its fetch the network's: a zero timer set after the insertion runs before it (Chrome and Firefox
// `ins inl dcl t0 dy`, csim-bench r13 `p_dyn_t0_0`). The clock moving on
// ends the wait, a task due earlier running first; so does the event loop running `BEHIND_WAITS` tasks past it, due, at the
// same instant, as real time would have let the response in by then: an `await new Promise(r => setTimeout(r))` loop polling
// for the frame's next document nests in no timer and moves the clock no further, here (`step_past_behind`). Each task's
// own wait, whatever other navigations came and went — a frame's `src` has two: its document asked, then its commit.
// Of those behind, a document that no network gives (`UNFETCHED_TURN`) comes first: a frame made at a `srcdoc` loads ahead of
// one made at a URL before it (Chrome 159, Firefox 162).
pub(crate) const AHEAD: u8 = 0;
const IN_TURN: u8 = 1;
const UNFETCHED_TURN: u8 = 2;
const BEHIND: u8 = 3;
const BEHIND_WAITS: u64 = 64;

impl Timers {
    // Whether the task of key `key` is queued still.
    pub(crate) fn holds(&self, key: i64) -> bool {
        self.by_key.contains_key(&key)
    }
    // Its networking tasks kept, the rest gone: its page's timers, its other platform tasks, animation frame and idle
    // callbacks.
    fn keep_network_tasks(&mut self) {
        let sources = std::mem::take(&mut self.sources);
        self.sources = sources.into_iter().filter(|&(_, s)| s == Source::Network).collect();
        let kept = &self.sources;
        self.order.retain(|&(.., key)| kept.contains_key(&key));
        self.by_key.retain(|key, _| kept.contains_key(key));
        self.by_ready = None;
        self.frames.clear();
        self.running.clear();
        self.idle.clear();
        self.runnable.clear();
    }
    fn add(&mut self, key: i64, timer: Timer) {
        self.order.insert((Due(timer.due), timer.turn, timer.seq, key));
        if let Some(by_ready) = &mut self.by_ready {
            by_ready.insert((Due(timer.ready), key));
        }
        self.by_key.insert(key, timer);
    }
    fn clear(&mut self, key: i64) -> bool {
        let Some(t) = self.by_key.remove(&key) else { return false };
        self.sources.remove(&key);
        self.order.remove(&(Due(t.due), t.turn, t.seq, key));
        if let Some(by_ready) = &mut self.by_ready {
            by_ready.remove(&(Due(t.ready), key));
        }
        true
    }
    // The task of it to run first by its realm's clock (`Timer::ready`), and when.
    fn first_ready(&mut self) -> Option<(f64, i64)> {
        let Timers { order, by_key, by_ready, .. } = self;
        let by_ready = by_ready.get_or_insert_with(|| order.iter().filter_map(|&(.., key)| Some((Due(by_key.get(&key)?.ready), key))).collect());
        by_ready.first().map(|&(Due(ready), key)| (ready, key))
    }
    // The task of key `key` to fall due at `due`, not when it was to.
    fn set_due(&mut self, key: i64, due: f64) {
        let Some(t) = self.by_key.get_mut(&key) else { return };
        self.order.remove(&(Due(t.due), t.turn, t.seq, key));
        t.due = due;
        self.order.insert((Due(due), t.turn, t.seq, key));
    }
    // HTML §8.6 timer task step 7: a repeating timer, its handler run, runs the timer initialization steps again — due
    // its timeout after it ran, clamped at its nesting level and a level deeper, ordered after every timer scheduled
    // before now, its handler's own — unless the handler cleared it. Its task over, what runs next is no timer task.
    // (…`seq` the place in the event loop's sequence it is queued at again, `RealmArena::end_timer_task`)
    fn end_task(&mut self, seq: u64) {
        self.in_task = false;
        let Some((key, run)) = self.repeating.take() else { return };
        let Some(t) = self.by_key.get_mut(&key) else { return };
        let Some(timeout) = t.period else { return };
        t.due = run + clamped(timeout, t.nesting);
        t.nesting += 1;
        t.seq = seq;
        self.order.insert((Due(t.due), t.turn, seq, key));
        if let Some(by_ready) = &mut self.by_ready {
            by_ready.insert((Due(t.ready), key));
        }
    }
}

// An idle request callback: its handle, the callback, and the task its `timeout` queued (§5.2 step 6) — cleared as the
// callback runs or is cancelled, so a long timeout keeps no event loop stepping for nothing.
struct IdleRequest {
    handle: u32,
    callback: v8::Global<v8::Value>,
    timeout: Option<i64>,
}

// requestIdleCallback §5.3 "start an idle period": its deadline 50 ms on at the most, and a frame's interval where an
// animation frame callback is waiting for the rendering update to come.
const IDLE_PERIOD_MAX_MS: f64 = 50.0;
const FRAME_INTERVAL_MS: f64 = 1000.0 / 60.0;

impl Timers {
    // §5.3 "start an idle period", at `now` and the script time `ran`: every callback requested since the last one
    // runnable after those still waiting; whether there is one to run.
    fn begin_idle(&mut self, now: f64, ran: f64) -> bool {
        self.runnable.extend(self.idle.drain(..));
        self.idle_began = (now, ran);
        !self.runnable.is_empty()
    }
    // §5.4 what is left at `now`, and the script time `ran`, of the idle period, as it stands — HTML's
    // "computeDeadline", which reads the event loop's LAST idle period start time each time it is called, so a
    // deadline kept into a later period reads that one (Chrome holds each to its own; spec over Blink): 50 ms from its
    // start at the most, a frame's interval where an animation frame callback waits for the rendering update
    // (`renders`, any document's of the event loop: HTML "has pending renders" asks each same-loop window) — one
    // requested during it too — and never past the event loop's task due first, `next` (any realm's of the agent: "the
    // event loop's next timer"). The scripts run since it began are gone of it, the callbacks' own: one that works
    // `while (deadline.timeRemaining() > 0)` ends. (Each a span less what has gone of it, so a period just begun has
    // its cap exactly.)
    fn idle_remaining(&self, now: f64, ran: f64, next: Option<f64>, renders: bool) -> f64 {
        let (began, ran_then) = self.idle_began;
        let cap = if renders { FRAME_INTERVAL_MS } else { IDLE_PERIOD_MAX_MS };
        let timer = next.map_or(f64::INFINITY, |due| due - now);
        ((cap - (now - began)).min(timer) - (ran - ran_then)).max(0.0)
    }
    // An idle request callback out of both lists: cancelled, or timed out.
    fn take_idle(&mut self, handle: u32) -> Option<IdleRequest> {
        for list in [&mut self.idle, &mut self.runnable] {
            if let Some(at) = list.iter().position(|r| r.handle == handle) {
                return list.remove(at);
            }
        }
        None
    }
}

impl RealmArena {
    // The place in the event loop's sequence of a task realm `cid` queues now: the next, or, a response to a fetch its
    // parser began as it scanned ahead (`speculative`), the next its parse kept for those as it began (script_fetch.rs
    // `parserBegins`) — the next of all past them.
    pub(crate) fn task_place(&mut self, cid: i32, speculative: bool) -> u64 {
        let kept = if speculative { self.realm_state_mut(cid).and_then(|s| s.speculative.as_mut()).and_then(Iterator::next) } else { None };
        kept.unwrap_or_else(|| self.event_loop.next_seq())
    }
    // …or, the task of a load a frame's load let go (`LOAD`), the one kept for its document as that load began to fire,
    // where one stands (`Timers::load_place`).
    fn load_place(&mut self, cid: i32) -> u64 {
        self.load_place_kept(cid).unwrap_or_else(|| self.task_place(cid, false))
    }
    fn load_place_kept(&mut self, cid: i32) -> Option<u64> {
        let clock = self.event_loop.clock;
        self.timers_of(cid)?.load_place.filter(|&(at, _)| at == clock).map(|(_, place)| place)
    }
    // Realm `cid`'s document's load, a frame's, beginning to fire (document_lifecycle.rs `docLoadNext`): the place in the
    // event loop's sequence of the load of realm `parent`'s document, which it delays, kept for that from here — the one
    // kept for its own where a frame of its kept one at this instant (a chain of loads keeps its first's), else the next —
    // unless a frame of the parent's kept an earlier one at this instant already.
    pub(crate) fn keep_load_place_for(&mut self, cid: i32, parent: i32) {
        let place = self.load_place_kept(cid).unwrap_or_else(|| self.event_loop.next_seq());
        let place = self.load_place_kept(parent).map_or(place, |kept| kept.min(place));
        let clock = self.event_loop.clock;
        if let Some(timers) = self.timers_of(parent) {
            timers.load_place = Some((clock, place));
        }
    }
    // The mark of the tasks queued on the event loop now: the timers and platform tasks scheduled so far, of every realm
    // of the agent, and its clock (`queued_by`).
    pub(crate) fn task_mark(&self) -> (u64, f64) {
        (self.event_loop.seq, self.event_loop.clock)
    }
    // …and whether some of them are still to run: scheduled by the mark and due by its clock — the occurrences queued
    // then, a repeating timer's later ones (scheduled again, past the mark) none: the mark's number, which the host runs
    // the event loop's tasks by (`runQueued`). What a reload's history step runs before it unloads the document
    // (HTML "apply the history step" step 12 queues its unloading as a global task on the document's window, after those
    // queued on its event loop before it — a `javascript:` URL's, a frame's timer due).
    pub(crate) fn queued_by(&mut self, mark: (u64, f64)) -> Option<u64> {
        (self.queued_count(mark, false) > 0).then_some(mark.0)
    }
    // …how many of them are left — what a run of them is capped at — and whether the event loop's next task is one of
    // them — where it is one queued after the mark (its turn ahead of theirs: an `AHEAD` one), the run stops, the rest
    // left to the event loop's own steps. `in_turn` counts none `BEHIND`: what a parser waiting on a fetch runs first
    // (script.rs `parser_waits`), the response it waits on landing ahead of the others due with it.
    fn queued_count(&mut self, (mark, clock): (u64, f64), in_turn: bool) -> u32 {
        let mut count = 0;
        for realm in self.event_loop_realms() {
            if let Some(t) = self.timers_of(realm) {
                let queued = |&&(_, turn, seq, _): &&(Due, u8, u64, i64)| seq <= mark && !(in_turn && turn > IN_TURN);
                count += t.order.iter().take_while(|&&(Due(due), ..)| due <= clock).filter(queued).count() as u32;
            }
        }
        count
    }
    // The mark a parser waiting on a fetch spins the event loop by (HTML "spin the event loop" until the fetch has landed,
    // its response a task queued as it began): the tasks queued by now and due, none `BEHIND` — none where none is. A step
    // under way — a frame's document committed by a task of it — spins all the same, a step nested in it (Chrome and
    // Firefox: a frame's zero timer before its parser-blocking script runs first, csim-bench r13 `s_frame_src*`).
    // (…the event loop's next task one of them: none `BEHIND` is due now where its next is one, as those sort behind the
    // rest due with them — the event loop's first task, kept found)
    pub(crate) fn spin_mark(&mut self) -> Option<u64> {
        let mark = self.task_mark();
        self.next_queued_by(mark, true).then_some(mark.0)
    }
    // What is left now, at the agent's script time `ran`, of realm `cid`'s idle period (`Timers::idle_remaining`), against
    // the event loop's next task.
    // (…"has pending renders": a rendering update any document of the event loop's is owed, `renders_owed`)
    fn idle_remaining(&mut self, cid: i32, ran: f64) -> f64 {
        let next = self.agent_first().map(|((Due(due), ..), _)| due);
        let now = self.event_loop.clock;
        let renders = self.renders_owed();
        self.timers_of(cid).map_or(0.0, |t| t.idle_remaining(now, ran, next, renders))
    }
    fn next_queued_by(&mut self, (mark, clock): (u64, f64), in_turn: bool) -> bool {
        self.agent_first().is_some_and(|((Due(due), turn, seq, _), _)| due <= clock && seq <= mark && !(in_turn && turn > IN_TURN))
    }
    // The realms whose tasks the event loop runs: the agent's (navigables.rs `agent_realms_unordered`), and those whose
    // contexts a task of their own disposed during the step under way, which run on to its end (`Timers::in_task`).
    pub(crate) fn event_loop_realms(&self) -> Vec<i32> {
        let mut realms = Vec::new();
        self.each_event_loop_realm(|r| realms.push(r));
        realms
    }
    // …each in turn, none collected.
    fn each_event_loop_realm(&self, mut visit: impl FnMut(i32)) {
        for &realm in self.agent_realms_unordered() {
            visit(realm);
        }
        if let Some(step) = self.event_loop.steps.last() {
            step.iter().filter(|&&r| !self.is_dropped(r)).for_each(|&r| visit(r));
        }
    }
    // …whether that is the page's alone — the common page's, whose event loop is asked of no other realm.
    fn page_alone(&self) -> bool {
        self.agent_realms_alone() && self.event_loop.steps.last().is_none_or(|step| step.is_empty())
    }
    // The event loop's task due first and its realm: each realm's list in its own order — by when a task falls due, its
    // turn, and when it was queued — and the realms' first tasks by when they fall due and were queued. A turn ahead is
    // its document's own (`AHEAD`: the end of its parse), not one over another document's tasks: a `javascript:` URL a
    // link in the page navigated its frame to, queued in the frame before the page's load, runs before it (WPT
    // navigating-across-documents/013, 015: the load comes after it, queued after it).
    fn agent_first(&self) -> Option<((Due, u8, u64, i64), i32)> {
        if let Some(first) = self.event_loop.first.get() {
            return first;
        }
        let first = self.agent_first_by(|t| t.order.first().copied());
        self.event_loop.first.set(Some(first));
        first
    }
    // The time on its clock the event loop runs to at a boundary of a user's gesture (keys.rs `TURN`): the boundary
    // before a key event that is a task of its own, and the one after `set`'s focus. To the next rendering opportunity
    // where a rendering update is owed — a user's keys come no faster than the frames, and an editor that puts the caret
    // where its last edit left it in an animation frame callback (Trix) has it there by the next key, as in Chrome and
    // Firefox typed a frame apart — or else to what is due now: a task, or the rendering opportunity that has come. None
    // where nothing is due by then. (Keys sent faster than the frames, through CDP or WebDriver BiDi, land in either
    // browser with no rendering update between some, and Trix then writes a line break after each character typed after
    // Enter: what a gesture whose keys came at one instant did every time.)
    pub(crate) fn turn_until(&self) -> Option<f64> {
        let clock = self.event_loop.clock;
        let next = self.event_loop.next_frame();
        let owed = self.renders_owed();
        if owed && next > clock {
            return Some(next);
        }
        let due = self.agent_first().is_some_and(|((Due(due), ..), _)| due <= clock);
        (due || owed).then_some(clock)
    }
    // Whether a rendering update is owed by any document of the event loop's: an animation frame callback requested, the
    // focus fixup owed, a canvas's bitmap to be shown elsewhere, a fullscreen event, a view transition's step, or a scroll event
    // pending ("run the scroll steps") — of one whose rendering is not suppressed.
    fn renders_owed(&self) -> bool {
        let mut owed = false;
        self.each_event_loop_realm(|r| {
            owed |= !self.rendering_held(r)
                && (self.realm_state(r).is_some_and(|s| {
                    !s.timers.frames.is_empty()
                        || s.timers.focus_fixup_owed
                        || !s.timers.canvases_owed.is_empty()
                        || !s.fullscreen_events.is_empty()
                        || s.view_transition.as_ref().is_some_and(|t| t.owes_frame)
                }) || self.realm_document(r).is_some_and(|doc| self.has_scroll_events(doc)));
        });
        owed
    }
    // When the crossing queue of another realm than `cid` whose head's time is the earliest before `when` has its turn:
    // none where none waits with an earlier one. (…a queue whose turn went with its realm's tasks waits for nothing.)
    fn earlier_elsewhere(&self, cid: i32, when: f64) -> Option<f64> {
        if self.page_alone() {
            return None;
        }
        let mut first: Option<(f64, f64)> = None;
        self.each_event_loop_realm(|realm| {
            let Some(state) = self.realm_state(realm).filter(|_| realm != cid) else { return };
            let Some(&(head, ..)) = state.crossings.queue.front() else { return };
            // (…one sent at no time — a stream's chunk, in its turn after its head — earlier than nothing)
            if head > 0.0 && head < first.map_or(when, |(earliest, _)| earliest) {
                let timers = &state.timers;
                let turn = timers.order.iter().find(|(.., key)| timers.sources.get(key) == Some(&Source::Turn));
                first = turn.map(|&(Due(due), ..)| (head, due)).or(first);
            }
        });
        first.map(|(_, turn)| turn)
    }
    // …none of a crossing queue's turns (`Source::Turn`).
    fn agent_first_task(&self) -> Option<((Due, u8, u64, i64), i32)> {
        self.agent_first_by(|t| t.order.iter().find(|&&(.., key)| t.sources.get(&key) != Some(&Source::Turn)).copied())
    }
    // Whether that is the task `key` of the page's.
    pub(crate) fn runs_next(&self, key: i64) -> bool {
        self.agent_first_task().is_some_and(|((.., first), realm)| (first, realm) == (key, 0))
    }
    // (…a realm's place among the realms that of the task of its list queued first of those due with its head: a task
    // `AHEAD` is ahead of its own document's tasks, and takes their place in the agent's sequence with it — ranked by
    // its own, queued later, it held every task of its realm queued before it behind the other realms' later ones: a
    // message posted to a frame from its container's `load` handler ran after a timer the page set after the post.
    // And the tasks `AHEAD` among themselves in the order they were queued, whichever realm's: where the realm first by
    // its place has one at its head, the one queued first of the realms' runs — the first of them takes the earliest
    // place any of them has. A frame's document opened, written and closed as its page parsed has "the end"'s task
    // queued before the page's own, and its load comes before the page's whatever timer the page set meanwhile, which
    // its place alone put the page's ahead by (Chrome and Firefox: `f-load, top-load`, rvw `T04`, `Q10`).)
    fn agent_first_by(&self, first_of: impl Fn(&Timers) -> Option<(Due, u8, u64, i64)>) -> Option<((Due, u8, u64, i64), i32)> {
        let head = |realm: i32| {
            let timers = &self.realm_state(realm)?.timers;
            let h = first_of(timers)?;
            let place = if h.1 == AHEAD { timers.order.range((h.0, IN_TURN, 0, i64::MIN)..).next().filter(|t| t.0 == h.0 && t.1 == IN_TURN).map_or(h.2, |t| t.2.min(h.2)) } else { h.2 };
            Some((h, place))
        };
        if self.page_alone() {
            return head(0).map(|(h, _)| (h, 0));
        }
        let mut first: Option<((Due, u8, u64, i64), u64, i32)> = None;
        let mut ahead: Option<((Due, u8, u64, i64), i32)> = None;
        self.each_event_loop_realm(|realm| {
            let Some((h, place)) = head(realm) else { return };
            if first.is_none_or(|(f, at, _)| (h.0, h.1.max(IN_TURN), place) < (f.0, f.1.max(IN_TURN), at)) {
                first = Some((h, place, realm));
            }
            if h.1 == AHEAD && ahead.is_none_or(|(f, _)| (h.0, h.2) < (f.0, f.2)) {
                ahead = Some((h, realm));
            }
        });
        let (h, _, realm) = first?;
        Some(ahead.filter(|(a, _)| h.1 == AHEAD && a.0 == h.0).unwrap_or((h, realm)))
    }
    // A task of key `key` taken: its own wait over, where it was `BEHIND`; the wait of those it ran past counted, and those
    // waiting `BEHIND_WAITS` made tasks in turn, ahead by when they were queued.
    fn step_past_behind(&mut self, key: i64) {
        self.event_loop.tasks_run += 1;
        if self.event_loop.behind.is_empty() {
            return;
        }
        let run = self.event_loop.tasks_run;
        let now = self.event_loop.clock;
        let mut waiting = std::mem::take(&mut self.event_loop.behind);
        waiting.retain_mut(|(from, realm, behind)| {
            if *behind == key {
                return false;
            }
            let Some(timers) = self.timers_of(*realm) else { return false };
            let Some(timer) = timers.by_key.get_mut(behind) else { return false };
            if timer.due > now {
                *from = run;
                return true;
            }
            if run - *from < BEHIND_WAITS {
                return true;
            }
            timers.order.remove(&(Due(timer.due), timer.turn, timer.seq, *behind));
            timers.order.insert((Due(timer.due), IN_TURN, timer.seq, *behind));
            timer.turn = IN_TURN;
            false
        });
        self.event_loop.behind = waiting;
        self.event_loop.changed();
    }
    // Realm `cid`'s timer task over: a repeating one queued again (`Timers::end_task`).
    fn end_timer_task(&mut self, cid: i32) {
        self.event_loop.changed();
        let rearms = self.timers_of(cid).is_some_and(|t| t.repeating.is_some());
        let seq = if rearms { self.event_loop.next_seq() } else { 0 };
        if let Some(timers) = self.timers_of(cid) {
            timers.end_task(seq);
        }
    }
    // Realm `cid`'s timers — the one entered, or one parked — none for a realm it has no state of.
    fn timers_of(&mut self, cid: i32) -> Option<&mut Timers> {
        if cid == self.cur() {
            Some(&mut self.timers)
        } else {
            self.parked_state(cid).map(|s| &mut s.timers)
        }
    }
    // Realm `cid`'s timers gone — its context begun anew or dropped — and its tasks' keys with them: their handlers held
    // its global, which nothing else does once its frame or window is gone.
    pub(crate) fn drop_timers(&mut self, cid: i32) {
        self.event_loop.changed();
        if let Some(timers) = self.timers_of(cid) {
            *timers = Timers::default();
        }
        self.task_keys.realms.retain(|_, &mut c| c != cid);
        // (…and the `selectionchange` tasks it had scheduled, whose flags would keep the next from being)
        self.selection_change_scheduled.retain(|&(realm, _)| realm != cid);
    }
    // …or its context disposed: gone now, or — by a task of its own — its requests' tasks as the step under way ends
    // (`Timers::in_task`), the rest gone now (a frame's interval, and a message it posted itself, ran on to the end of
    // the step its own script removed the frame in, where Chrome and Firefox run neither) — and none taken after.
    pub(crate) fn discard_timers(&mut self, cid: i32) {
        self.event_loop.changed();
        self.task_keys.discarded.insert(cid);
        let runs_on = self.timers_of(cid).is_some_and(|t| t.in_task) && self.event_loop.steps.last_mut().is_some_and(|step| {
            if !step.contains(&cid) {
                step.push(cid);
            }
            true
        });
        if !runs_on {
            self.drop_timers(cid);
        } else if let Some(timers) = self.timers_of(cid) {
            timers.keep_network_tasks();
            self.selection_change_scheduled.retain(|&(realm, _)| realm != cid);
        }
    }
    // …or begun anew, in a new context: it takes timers again.
    pub(crate) fn timers_begin(&mut self, cid: i32) {
        self.task_keys.discarded.remove(&cid);
        self.drop_timers(cid);
    }
    // Whether realm `cid`'s context is gone — dropped, or disposed — where nothing it holds may root it again.
    pub(crate) fn context_gone(&self, cid: i32) -> bool {
        self.is_dropped(cid) || self.task_keys.discarded.contains(&cid)
    }
    // Whether realm `cid` takes a timer: not one dropped, nor one disposed, but one running on to the step's end.
    fn takes_timers(&mut self, cid: i32) -> bool {
        if self.is_dropped(cid) {
            return false;
        }
        !self.task_keys.discarded.contains(&cid) || self.event_loop.steps.last().is_some_and(|step| step.contains(&cid))
    }
    // …and whether it takes one its page's script sets — a timer, an animation frame or an idle callback: none of a
    // disposed one, even in its own step's last tasks (a frame's task removing its own container sets none that run,
    // Chrome), whose engine's tasks alone run on to the step's end (`takes_timers`).
    fn takes_page_timers(&mut self, cid: i32) -> bool {
        !self.is_dropped(cid) && !self.task_keys.discarded.contains(&cid)
    }
}

// (…and, as the agent's main realm begins anew, the event loop's steps run in a new context, with no rendering update
// behind them: `EventLoop::rendered` — its `active` kept, what the host was last told, which its next idle corrects)
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    if context_id == 0 {
        let event_loop = &mut dom(scope).arena.event_loop;
        event_loop.rendered = None;
        event_loop.renders.clear();
        event_loop.followed = false;
        event_loop.held = false;
        event_loop.asked = false;
    }
    register(scope, ns, "clockNow", clock_now);
    register(scope, ns, "eventLoopNow", event_loop_now);
    register(scope, ns, "clockTo", clock_to);
    register(scope, ns, "clockBy", clock_by);
    register(scope, ns, "clockFollow", clock_follow);
    register(scope, ns, "timersWake", timers_wake);
    register(scope, ns, "timersWakeForRendering", timers_wake_for_rendering);
    register(scope, ns, "timersIdle", timers_idle);
    register(scope, ns, "timersHold", timers_hold);
    register(scope, ns, "timersActive", timers_active);
    register(scope, ns, "workerAsk", worker_ask);
    register(scope, ns, "workerAsked", worker_asked);
    register(scope, ns, "timerAdd", timer_add);
    register(scope, ns, "timerClear", timer_clear);
    register(scope, ns, "timerNext", timer_next);
    register(scope, ns, "realmPending", realm_pending);
    register(scope, ns, "timersQueuedBy", timers_queued_by);
    register(scope, ns, "timerNextQueuedBy", timer_next_queued_by);
    register(scope, ns, "nextTimerDelay", next_timer_delay);
    register(scope, ns, "timerOnceAwaited", timer_once_awaited);
    register(scope, ns, "timerTaskEnd", timer_task_end);
    register(scope, ns, "agentStep", agent_step);
    register(scope, ns, "agentNext", agent_next);
    register(scope, ns, "crossingAdd", crossing_add);
    register(scope, ns, "crossingNext", crossing_next);
    register(scope, ns, "crossingTurnDelay", crossing_turn_delay);
    register(scope, ns, "swAsked", sw_asked);
    register(scope, ns, "swAnswered", sw_answered);
    register(scope, ns, "agentFramesOwed", agent_frames_owed);
    register(scope, ns, "agentReady", agent_ready);
    register(scope, ns, "renderBegins", render_begins);
    register(scope, ns, "renderNext", render_next);
    register(scope, ns, "renderEnds", render_ends);
    register(scope, ns, "stepRenderOwed", step_render_owed);
    register(scope, ns, "stepRenderAt", step_render_at);
    register(scope, ns, "stepRendered", step_rendered);
    register(scope, ns, "stepAnimFrameAt", step_anim_frame_at);
    register(scope, ns, "stepLookAt", step_look_at);
    register(scope, ns, "stepPin", step_pin);
    register(scope, ns, "agentRealms", agent_realms);
    register(scope, ns, "agentSettleGen", agent_settle_gen);
    register(scope, ns, "frameAdd", frame_add);
    register(scope, ns, "frameCancel", frame_cancel);
    register(scope, ns, "frameBegin", frame_begin);
    register(scope, ns, "frameNext", frame_next);
    register(scope, ns, "frameEnd", frame_end);
    register(scope, ns, "frameCount", frame_count);
    register(scope, ns, "idleAdd", idle_add);
    register(scope, ns, "canvasesOwed", canvases_owed);
    register(scope, ns, "idleTake", idle_take);
    register(scope, ns, "idleBegin", idle_begin);
    register(scope, ns, "idleNext", idle_next);
    register(scope, ns, "idleRemaining", idle_remaining);
}

// __dom.frameAdd(callback) -> its id: an animation frame callback of the calling realm's — none kept for a realm that
// takes no page timers (`takes_page_timers`), which answers with an id all the same.
fn frame_add(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let callback = v8::Global::new(scope, args.get(0));
    let cid = realm_id(scope);
    let arena = &mut dom(scope).arena;
    let takes = arena.takes_page_timers(cid);
    let timers = &mut arena.enter(cid).timers;
    timers.last_frame += 1;
    let id = timers.last_frame;
    if takes {
        timers.frames.push_back((id, callback));
        wake(scope);
    }
    rv.set_uint32(id);
}

// __dom.frameCancel(id) — the calling realm's callback of that id cancelled, whether still to be run in this frame or
// in the next.
fn frame_cancel(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return };
    let cid = realm_id(scope);
    let timers = &mut dom(scope).arena.enter(cid).timers;
    // (…both in the order of their ids, which only grow: the frame's leftovers, then those requested after it began)
    if let Ok(at) = timers.frames.binary_search_by_key(&id, |&(f, _)| f) {
        timers.frames.remove(at);
    } else if let Ok(at) = timers.running.binary_search_by_key(&id, |&(f, _)| f) {
        timers.running.remove(at);
    }
}

// __dom.frameBegin() -> how many callbacks the frame now beginning runs: those requested so far, taken — none where a
// frame is still running its own (a step a callback of it runs, nested), whose callbacks are its to run.
fn frame_begin(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let timers = &mut dom(scope).arena.enter(cid).timers;
    if !timers.running.is_empty() {
        return rv.set_uint32(0);
    }
    let frame = std::mem::take(&mut timers.frames);
    timers.running.extend(frame);
    rv.set_uint32(timers.running.len() as u32);
}

// __dom.frameNext() -> the frame's next callback not cancelled, taken, or undefined once it has run them all.
fn frame_next(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let Some((_, callback)) = dom(scope).arena.enter(cid).timers.running.pop_front() else { return };
    let callback = v8::Local::new(scope, callback);
    rv.set(callback);
}

// __dom.frameEnd() — the frame begun has ended: any of its callbacks not run — where something left its loop — go back
// before those requested since, to run in the next.
fn frame_end(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let timers = &mut dom(scope).arena.enter(cid).timers;
    while let Some(left) = timers.running.pop_back() {
        timers.frames.push_front(left);
    }
}

// Realm `cid`'s next rendering update owes the focus fixup (focus_update.rs `focus_fixup`): the loop kept stepping until
// the update that runs it, whatever else a step leaves pending.
pub(crate) fn owe_focus_fixup(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    dom(scope).arena.enter(cid).timers.focus_fixup_owed = true;
    wake(scope);
}

// Realm `cid`'s next rendering update owes the `<canvas>` that shows the OffscreenCanvas `canvas` its bitmap.
pub(crate) fn owe_canvas(scope: &mut v8::PinScope<'_, '_>, cid: i32, canvas: v8::Global<v8::Object>) {
    dom(scope).arena.enter(cid).timers.canvases_owed.push(canvas);
    wake(scope);
}
// __dom.canvasesOwed() -> the calling realm's, owed no longer.
fn canvases_owed(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let owed = std::mem::take(&mut dom(scope).arena.enter(cid).timers.canvases_owed);
    let owed: Vec<v8::Local<'_, v8::Value>> = owed.into_iter().map(|canvas| v8::Local::new(scope, canvas).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &owed).into());
}

// __dom.frameCount() -> how many callbacks the calling realm has requested for a frame to come.
fn frame_count(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_uint32(dom(scope).arena.enter(cid).timers.frames.len() as u32);
}

// __dom.idleAdd(callback, timeout, timedOut) -> its handle: an idle request callback of the calling realm's
// (requestIdleCallback §5.2) — and, for a timeout, a task queued to run `timedOut(handle)` that long after — none kept
// for a realm that takes no timers (a removed frame's), which answers with a handle all the same.
fn idle_add(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let callback = v8::Global::new(scope, args.get(0));
    let timeout = args.get(1).number_value(scope).unwrap_or(0.0);
    let timed_out = v8::Global::new(scope, args.get(2));
    let cid = realm_id(scope);
    let handle = {
        let timers = &mut dom(scope).arena.enter(cid).timers;
        timers.last_idle += 1;
        timers.last_idle
    };
    let handle_value: v8::Local<v8::Value> = v8::Integer::new_from_unsigned(scope, handle).into();
    let list: v8::Local<v8::Value> = v8::Array::new_with_elements(scope, &[handle_value]).into();
    let list = v8::Global::new(scope, list);
    let d = dom(scope);
    let ready = crate::agent_clock::queued_at(d, cid) + timeout;
    let arena = &mut d.arena;
    if arena.takes_page_timers(cid) {
        let timeout = (timeout > 0.0).then(|| {
            arena.task_keys.last -= 1;
            let key = arena.task_keys.last;
            arena.task_keys.realms.insert(key, cid);
            let due = arena.event_loop.now() + timeout;
            let seq = arena.event_loop.next_seq();
            arena.event_loop.changed();
            let timer = Timer { due, turn: IN_TURN, seq, handler: timed_out, args: Some(list), period: None, nesting: 0, held: false, ready };
            arena.enter(cid).timers.add(key, timer);
            key
        });
        arena.enter(cid).timers.idle.push_back(IdleRequest { handle, callback, timeout });
        wake(scope);
    }
    rv.set_uint32(handle);
}
// An idle request callback taken from its list — run, cancelled or timed out — its timeout's task gone with it.
fn taken_idle(arena: &mut RealmArena, cid: i32, request: IdleRequest) -> v8::Global<v8::Value> {
    if let Some(key) = request.timeout {
        arena.event_loop.changed();
        arena.task_keys.realms.remove(&key);
        arena.enter(cid).timers.clear(key);
    }
    request.callback
}
// __dom.idleTake(handle, cancelled) -> the calling realm's idle request callback of that handle, out of whichever list it
// is in, or undefined for one that ran or never was — `cancelled`, the host told where that was the event loop's last
// work (`idle`); a timed-out one's, run in the task that took it, which the loop's end tells.
fn idle_take(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = args.get(0).uint32_value(scope) else { return };
    let cancelled = args.get(1).is_true();
    let cid = realm_id(scope);
    let arena = &mut dom(scope).arena;
    let Some(request) = arena.enter(cid).timers.take_idle(handle) else { return };
    let callback = taken_idle(arena, cid, request);
    if cancelled {
        idle(scope, cid);
    }
    let callback = v8::Local::new(scope, callback);
    rv.set(callback);
}
// __dom.idleBegin() -> whether the idle period the calling realm's event loop begins now has a callback to run
// (`Timers::begin_idle`).
fn idle_begin(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let d = dom(scope);
    let (now, ran) = (d.arena.event_loop.clock, d.agent_time.script_time(false));
    rv.set_bool(d.arena.enter(cid).timers.begin_idle(now, ran));
}
// __dom.idleNext() -> [handle, callback]: the idle period's next runnable callback, taken — undefined once there is none,
// or its deadline has passed (§5.5 "invoke idle callbacks": the rest wait for the next).
fn idle_next(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let d = dom(scope);
    let ran = d.agent_time.script_time(false);
    let arena = &mut d.arena;
    if arena.idle_remaining(cid, ran) <= 0.0 {
        return;
    }
    let Some(request) = arena.enter(cid).timers.runnable.pop_front() else { return };
    let handle = request.handle;
    let callback = taken_idle(arena, cid, request);
    let handle = v8::Integer::new_from_unsigned(scope, handle).into();
    let callback = v8::Local::new(scope, callback);
    rv.set(v8::Array::new_with_elements(scope, &[handle, callback]).into());
}
// __dom.idleRemaining() -> what is left of the calling realm's idle period, as it stands (`Timers::idle_remaining`).
fn idle_remaining(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let d = dom(scope);
    let ran = d.agent_time.script_time(true);
    rv.set_double(d.arena.idle_remaining(cid, ran));
}

// __dom.agentStep(begins) — a step of the event loop begins, or ends: a realm whose context a task of its own disposed
// during it runs on with it to here, and takes its timers with it as it ends (`discard_timers`).
fn agent_step(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let arena = &mut dom(scope).arena;
    arena.event_loop.changed();
    if args.get(0).is_true() {
        arena.event_loop.steps.push(Vec::new());
        return;
    }
    let Some(realms) = arena.event_loop.steps.pop() else { return };
    for realm in realms {
        if arena.task_keys.discarded.contains(&realm) && !arena.event_loop.steps.iter().any(|step| step.contains(&realm)) {
            arena.drop_timers(realm);
        }
    }
}

// __dom.clockNow() -> the time the event loop's clock reads. __dom.eventLoopNow() -> the time what it schedules now counts
// from (`EventLoop::now`).
fn clock_now(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_double(dom(scope).arena.event_loop.clock);
}
fn event_loop_now(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_double(dom(scope).arena.event_loop.now());
}

// The event loop's clock on to `to`, where it stands before it — whether it moved — and the host's window clock told
// (`EventLoop::told`): a task in the middle of a step that posts to a worker posts at its own time, and the worker must
// not read the time the step began at (Browser#run_worker). Every move of the clock is this one, whichever op makes it.
pub(crate) fn move_clock(scope: &mut v8::PinScope<'_, '_>, to: f64) -> bool {
    let event_loop = &mut dom(scope).arena.event_loop;
    if !(to > event_loop.clock) || !to.is_finite() {
        return false;
    }
    event_loop.clock = to;
    if let Some(told) = &event_loop.told {
        told.moved(to);
    }
    true
}

// __dom.clockTo(time) — the event loop's clock on to `time`, where it stands before it (`move_clock`): the virtual time a
// worker's answer took while the window waited on it in place (Browser#await_worker_reply), which passed for the window
// too.
fn clock_to(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(time) = args.get(0).number_value(scope) else { return };
    move_clock(scope, time);
}

// __dom.clockBy(ms) — the event loop's clock on by `ms`: a script's that waited that long inside a sync XHR, for a
// worker's answer or its server's counted sleeps — which `Date` and `performance.now()` show as they advance by `ms`, the
// real time the wait took none of their script time (agent_clock.rs `agentWait`), and where the clock is held, the hold
// with it (`hold_on`).
fn clock_by(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let ms = args.get(0).number_value(scope).unwrap_or(0.0);
    if ms > 0.0 {
        let to = dom(scope).arena.event_loop.clock + ms;
        move_clock(scope, to);
        crate::agent_clock::hold_on(dom(scope), ms);
    }
}

// __dom.clockFollow() — the window's workers follow its clock from now (a worker, a service worker or a remote port
// made, in any realm of the agent): a task that asks one something ends its step (`workerAsk`).
fn clock_follow(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    dom(scope).arena.event_loop.followed = true;
}

// The host told the event loop has work, where it was told it had none (`EventLoop::active`): a timer, a task, an
// animation frame or idle callback added (`timerAdd`, `frameAdd`, `idleAdd`), or what another module keeps the loop
// stepping for — an observation, a lazy image, an autofocus candidate, an animation a flush started (`timersWake`).
pub(crate) fn wake(scope: &mut v8::PinScope<'_, '_>) {
    if !dom(scope).arena.event_loop.active {
        tell(scope, true);
    }
}
// …for the frames an animation of realm `cid`'s a style flush or a Web Animations call started needs — one waiting on one
// to start (its `ready`), or running to an end its events and its finished state fall at: time passes for it as it would
// in a browser, though nothing else on the page waits (one with no end — a spinner — does not keep the page busy alone:
// frames for it would be rendered for as long as the page is open) — or for the images a flush left owed their fetch: a
// read's restyle of a page with nothing else to run, which the next rendering update fetches.
pub(crate) fn wake_for_rendering(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    if dom(scope).arena.event_loop.active {
        return;
    }
    let images = dom(scope).arena.realm_state(cid).is_some_and(|st| st.css_images.borrow().owed());
    if images || crate::animation_ops::frames_due(scope, cid) {
        tell(scope, true);
    }
}
// …and told it has none, unless it is held (`EventLoop::held`) or has work still: the calling realm, or any realm the
// event loop steps from the main one down — its frames, the windows it opened, theirs. A frame's queue empty is not the
// loop idle: the callback it just ran may have queued a task in its parent (a cross-realm `postMessage`), which the
// driver would never have stepped to. (The calling realm first: its own work is the common answer, the walk the rare
// one.)
pub(crate) fn idle(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let event_loop = &dom(scope).arena.event_loop;
    if !event_loop.active || event_loop.held || pending(scope, cid, false) || pending(scope, 0, true) {
        return;
    }
    tell(scope, false);
}
// (…through the calling realm's bindings, which tell it where the host still hears that realm — a disposed frame's
// window, whose functions a page kept, has none — and the flag as the host has it)
fn tell(scope: &mut v8::PinScope<'_, '_>, active: bool) {
    let flag = v8::Boolean::new(scope, active).into();
    if crate::dom::call_host_step(scope, "tellTimersActive", &[flag]).is_some_and(|told| told.is_true()) {
        dom(scope).arena.event_loop.active = active;
    }
}

// __dom.timersWake() — the host told the event loop has work (`wake`).
fn timers_wake(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    wake(scope);
}
// __dom.timersWakeForRendering() — …for what a style flush or a Web Animations call started (`wake_for_rendering`).
fn timers_wake_for_rendering(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    wake_for_rendering(scope, cid);
}
// __dom.timersIdle() — …and told it has none, where it has none (`idle`): as a step of it ends, or a task it was to run
// is gone.
fn timers_idle(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    idle(scope, cid);
}
// __dom.timersHold(held) — the host's flag held as it is, or let go of (`EventLoop::held`): told then whether the loop
// went idle meanwhile.
fn timers_hold(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let held = args.get(0).is_true();
    dom(scope).arena.event_loop.held = held;
    if !held {
        let cid = realm_id(scope);
        idle(scope, cid);
    }
}
// __dom.timersActive() -> whether the host is told the event loop has work.
fn timers_active(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(dom(scope).arena.event_loop.active);
}
// __dom.workerAsk() — a task asked a worker something it answers on its own event loop (`EventLoop::asked`): none of a
// page whose workers do not follow its clock (`clockFollow`) — a BroadcastChannel among its frames alone ends no step.
fn worker_ask(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let event_loop = &mut dom(scope).arena.event_loop;
    event_loop.asked |= event_loop.followed;
}
// __dom.workerAsked(take) -> whether a task asked a worker something since it was last taken — taken, with `take`.
fn worker_asked(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let take = args.get(0).is_true();
    let event_loop = &mut dom(scope).arena.event_loop;
    rv.set_bool(event_loop.asked);
    if take {
        event_loop.asked = false;
    }
}

// A task of the engine's own — an element task: a toggle event's, a dialog's `close` — queued on the event loop now, by
// the bindings' step (timers.js `queueTask`; `timer_add` wakes the loop): its key, which `cancel_task` takes
// back (None: no bindings to queue it, or a script was terminated).
pub(crate) fn queue_task(scope: &mut v8::PinScope<'_, '_>, task: v8::Local<'_, v8::Function>) -> Option<i64> {
    queue_task_in(scope, task, 0.0)
}
// …and one due `delay` ms from now: a response landing as far after its fetch as its server took (media.rs).
pub(crate) fn queue_task_in(scope: &mut v8::PinScope<'_, '_>, task: v8::Local<'_, v8::Function>, delay: f64) -> Option<i64> {
    let delay = v8::Number::new(scope, delay.max(0.0)).into();
    let key = crate::dom::call_host_step(scope, "setTimeout", &[task.into(), delay])?;
    key.integer_value(scope)
}
// …and one of realm `realm`'s event loop, queued by the engine itself: `task` called with `args` as it runs — in that
// realm's step, which `task`, a function of the calling realm's bindings, finds its global from — a plain task, in turn
// with whatever else is due now (a `storage` event's: HTML "queue a global task on the DOM manipulation task source",
// storage_areas.rs). Its key; none for a realm that takes no tasks.
pub(crate) fn queue_task_at(scope: &mut v8::PinScope<'_, '_>, realm: i32, task: v8::Local<'_, v8::Function>, args: &[v8::Local<'_, v8::Value>]) -> Option<i64> {
    queue_at(scope, realm, task, args, false)
}
// …one that runs next, ahead of whatever else is due now but those queued so before it: the end of the task that queues it, for
// what both browsers leave until then (media.rs `select_soon`) — on the event loop of the realm's top-level document, which a frame
// gone meanwhile takes none from.
pub(crate) fn queue_next(scope: &mut v8::PinScope<'_, '_>, realm: i32, task: v8::Local<'_, v8::Function>) -> Option<i64> {
    let arena = &mut dom(scope).arena;
    let top = arena.top_level_realm(realm);
    let realm = if arena.takes_timers(top) { top } else { realm };
    queue_at(scope, realm, task, &[], true)
}
fn queue_at(scope: &mut v8::PinScope<'_, '_>, realm: i32, task: v8::Local<'_, v8::Function>, args: &[v8::Local<'_, v8::Value>], next: bool) -> Option<i64> {
    let handler = v8::Global::new(scope, v8::Local::<v8::Value>::from(task));
    let list: v8::Local<v8::Value> = v8::Array::new_with_elements(scope, args).into();
    let list = v8::Global::new(scope, list);
    let d = dom(scope);
    if !d.arena.takes_timers(realm) {
        return None;
    }
    let ready = crate::agent_clock::queued_at(d, realm);
    let arena = &mut d.arena;
    arena.task_keys.last -= 1;
    let key = arena.task_keys.last;
    arena.task_keys.realms.insert(key, realm);
    let due = arena.event_loop.clock;
    let seq = if next {
        let event_loop = &mut arena.event_loop;
        (event_loop.next, event_loop.seq) = (event_loop.next + 1, event_loop.seq.max(IN_SEQUENCE));
        event_loop.next
    } else {
        arena.task_place(realm, false)
    };
    arena.event_loop.changed();
    let timer = Timer { due, turn: IN_TURN, seq, handler, args: Some(list), period: None, nesting: 0, held: false, ready };
    arena.enter(realm).timers.add(key, timer);
    wake(scope);
    Some(key)
}
pub(crate) fn cancel_task(scope: &mut v8::PinScope<'_, '_>, key: i64) -> Option<()> {
    let key = v8::Number::new(scope, key as f64).into();
    crate::dom::call_host_step(scope, "clearTimeout", &[key]).map(drop)
}

// __dom.timerAdd(handler, args, timeout, repeats, task, ahead, source) -> its key: a timer of the calling realm's,
// falling due `timeout` ms after now on the event loop's clock — never, for one that is no finite time — and, `repeats`,
// again that long after each run: a page's (`task` false: a positive id), nested in the timer task running and clamped
// by its nesting level, or one the platform queues (`task` true: a negative key), which neither nests nor is clamped —
// and, `ahead`, runs ahead of those due with it (`AHEAD`; a page's timer never). A page's, or a platform task of a
// timeout — an XHR's `timeout`, an AbortSignal's — falls due later the first time by what the realm's `Date` stands ahead
// of this clock by (agent_clock.rs `timer_times`), which its timeout is counted from, and runs no earlier on its realm's
// clock than its timeout after it was set (`Timer::held`). A platform task of a source the event loop treats apart
// is kept as one (`source`: 1 a crossing queue's turn, which neither, 2 a request's, 3 a response's, `BEHIND` those due
// with it — `Source` — 4 a response to a fetch the parser began as it scanned ahead, behind them alike but in turn as of
// the parse's beginning: Chrome and Firefox, whose preload scanners fetch a page's scripts as its bytes come, land an
// `async` one ahead of a script its inline script inserted, csim-bench r13 `y_dynasync_false`, and ahead of a frame's
// document the parse inserted before it, `y_frame_flag2` — script_fetch.rs `parserBegins`).
fn timer_add(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let handler = v8::Global::new(scope, args.get(0));
    let list = args.get(1);
    let list = (!list.is_null_or_undefined()).then(|| v8::Global::new(scope, list));
    let timeout = args.get(2).number_value(scope).unwrap_or(0.0);
    let repeats = args.get(3).is_true();
    let task = args.get(4).is_true();
    let code = if task { args.get(6).int32_value(scope).unwrap_or(0) } else { 0 };
    let source = Source::of(code);
    let turn = match source {
        Some(Source::Response) => if code == UNFETCHED { UNFETCHED_TURN } else { BEHIND },
        _ if task && args.get(5).is_true() => AHEAD,
        _ => IN_TURN,
    };
    let cid = realm_id(scope);
    let d = dom(scope);
    let nesting = if task { 0 } else { d.arena.event_loop.task_nesting.unwrap_or(0) };
    let timeout = if task { timeout } else { clamped(timeout, nesting) };
    let held = timeout > 0.0 && source != Some(Source::Turn);
    let (ready, lead) = if held || !task {
        crate::agent_clock::timer_times(d, cid, timeout)
    } else if source == Some(Source::Turn) {
        (f64::INFINITY, 0.0)
    } else {
        (crate::agent_clock::queued_at(d, cid), 0.0)
    };
    let arena = &mut d.arena;
    let now = arena.event_loop.clock;
    let takes = if task { arena.takes_timers(cid) } else { arena.takes_page_timers(cid) };
    let due = Some(now + timeout + lead).filter(|d| d.is_finite()).unwrap_or(f64::MAX);
    let period = repeats.then_some(timeout);
    let key = if task {
        arena.task_keys.last -= 1;
        if takes {
            arena.task_keys.realms.insert(arena.task_keys.last, cid);
        }
        arena.task_keys.last
    } else {
        let timers = &mut arena.enter(cid).timers;
        timers.last_id += 1;
        timers.last_id
    };
    // (…a realm that takes none answers with a key all the same, which names nothing)
    if takes {
        let seq = if code == LOAD { arena.load_place(cid) } else { arena.task_place(cid, code == SPECULATIVE) };
        arena.event_loop.changed();
        let timers = &mut arena.enter(cid).timers;
        let nesting = if task { 0 } else { nesting + 1 };
        let behind = turn > IN_TURN;
        timers.add(key, Timer { due, turn, seq, handler, args: list, period, nesting, held, ready });
        if let Some(source) = source {
            timers.sources.insert(key, source);
        }
        if behind {
            let run = arena.event_loop.tasks_run;
            arena.event_loop.behind.push((run, cid, key));
        }
        wake(scope);
    }
    rv.set_double(key as f64);
}

// __dom.timerClear(key) -> whether a timer was cleared: a page's of the calling realm's, or a task of whichever realm
// queued it.
fn timer_clear(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(key) = args.get(0).integer_value(scope) else { return rv.set_bool(false) };
    let caller = realm_id(scope);
    let arena = &mut dom(scope).arena;
    let cid = if key < 0 { arena.task_keys.realms.remove(&key) } else { Some(caller) };
    arena.event_loop.changed();
    let cleared = cid.and_then(|cid| arena.timers_of(cid)).is_some_and(|timers| timers.clear(key));
    if cleared {
        idle(scope, caller);
    }
    rv.set_bool(cleared);
}

// __dom.timerTaskEnd(checkpointed) — the task the calling realm's last `timerNext` took has run, and then, `checkpointed`,
// the microtasks it left, whose timers nest in it (Chrome 159's and Firefox 162's: a loop of `await`ed `setTimeout(…, 0)`s is
// clamped as a chain of them is; HTML's microtask is the running task of its own, of no nesting level): what runs next is no
// timer task until another is taken.
fn timer_task_end(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = &mut dom(scope).arena;
    if args.get(0).is_true() {
        arena.event_loop.task_nesting = None;
    } else {
        arena.end_timer_task(cid);
    }
}

// __dom.timerNext(limit) -> `[handler, args, page]`: the calling realm's next timer, where it falls due by `limit` — taken
// from the list, one that repeats to be scheduled again as its task ends (`timerTaskEnd`); undefined for none. The clock
// is moved on to when it falls due (`move_clock`), and its realm's clock held on to the time it runs no earlier than
// (`Timer::held`) — a repeating one's next counted from now. A page's (`page`) is the timer task
// running from here, a platform task none. (A task a terminated handler never ended is ended here first.)
fn timer_next(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    crate::csp::collect(scope);
    let limit = args.get(0).number_value(scope).unwrap_or(f64::INFINITY);
    let cid = realm_id(scope);
    let d = dom(scope);
    let arena = &mut d.arena;
    let now = arena.event_loop.clock;
    arena.end_timer_task(cid);
    arena.event_loop.task_nesting = None;
    let timers = &mut arena.enter(cid).timers;
    let Some(&(Due(due), turn, seq, key)) = timers.order.first().filter(|&&(Due(due), ..)| due <= limit) else { return };
    timers.order.remove(&(Due(due), turn, seq, key));
    timers.sources.remove(&key);
    timers.in_task = true;
    arena.step_past_behind(key);
    let timers = &mut arena.enter(cid).timers;
    let run = due.max(now);
    let repeats = timers.by_key.get(&key).and_then(|t| t.period);
    let (handler, list, nesting, held, ready) = match repeats {
        Some(_) => {
            let Some(t) = timers.by_key.get(&key) else { return };
            timers.repeating = Some((key, run));
            (t.handler.clone(), t.args.clone(), Some(t.nesting), t.held, t.ready)
        }
        None => {
            let Some(t) = timers.by_key.remove(&key) else { return };
            arena.task_keys.realms.remove(&key);
            (t.handler, t.args, (key > 0).then_some(t.nesting), t.held, t.ready)
        }
    };
    if let Some(by_ready) = &mut arena.enter(cid).timers.by_ready {
        by_ready.remove(&(Due(ready), key));
    }
    arena.event_loop.task_nesting = nesting;
    move_clock(scope, due);
    let d = dom(scope);
    if held {
        crate::agent_clock::hold(d, cid, ready);
    }
    if let Some(timeout) = repeats {
        let next = crate::agent_clock::timer_times(d, cid, clamped(timeout, nesting.unwrap_or(0))).0;
        if let Some(t) = d.arena.timers_of(cid).and_then(|timers| timers.by_key.get_mut(&key)) {
            t.ready = next;
        }
    }
    let handler = v8::Local::new(scope, handler);
    let list = list.map_or_else(|| v8::undefined(scope).into(), |l| v8::Local::new(scope, l));
    let page = v8::Boolean::new(scope, key > 0).into();
    rv.set(v8::Array::new_with_elements(scope, &[handler, list, page]).into());
}

// __dom.realmPending(realm, subtree) -> whether realm `realm` (the calling one, for null) has work its event loop is to
// run — a timer, an animation frame or idle callback, an observation, the focus fixup or a scroll event owed at its next
// rendering update (`GEN_OBSERVATIONS`, `Timers::focus_fixup_owed`, scroll_events.rs), a CSS image owed its fetch there (rendered.rs `CssImages::owed`), an autofocus candidate a flush
// is owed for, an animation that needs frames (`frames_due`) — and, with `subtree`, any realm of its child navigables
// does, theirs too: what keeps the driver stepping the page.
fn realm_pending(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = if args.get(0).is_int32() { args.get(0).int32_value(scope).unwrap_or(0) } else { realm_id(scope) };
    let subtree = args.get(1).is_true();
    rv.set_bool(pending(scope, realm, subtree));
}
fn pending(scope: &mut v8::PinScope<'_, '_>, realm: i32, subtree: bool) -> bool {
    let arena = &dom(scope).arena;
    if arena.is_dropped(realm) {
        return false;
    }
    let tasks = arena.realm_state(realm).is_some_and(|st| !st.timers.by_key.is_empty() || !st.timers.idle.is_empty() || !st.timers.runnable.is_empty());
    if tasks || rendering_requested(arena, realm) || crate::animation_ops::frames_due(scope, realm) {
        return true;
    }
    subtree && dom(scope).arena.stepped_realms(realm).into_iter().any(|child| pending(scope, child, true))
}

// Whether realm `realm` has asked for a rendering update: an animation frame callback, an observation, the focus fixup or a
// scroll event owed at it (`GEN_OBSERVATIONS`, `Timers::focus_fixup_owed`, scroll_events.rs), a CSS image owed its fetch
// there (rendered.rs `CssImages::owed`), a look for the paints the page asks for (paint_timing.rs), an autofocus candidate a flush is owed for, a frame lazy loading put off and no update
// has looked at, or a view transition its capture or its end — none while one has its document's rendering suppressed.
fn rendering_requested(arena: &crate::dom::RealmArena, realm: i32) -> bool {
    if arena.rendering_held(realm) {
        return false;
    }
    let own = arena.realm_state(realm).is_some_and(|st| {
        st.view_transition.as_ref().is_some_and(|t| t.owes_frame) || !st.timers.frames.is_empty() || st.timers.focus_fixup_owed || !st.timers.canvases_owed.is_empty() || !st.fullscreen_events.is_empty() || st.generations.get(crate::dom::GEN_OBSERVATIONS) != 0 || st.css_images.borrow().owed()
    });
    own || crate::paint_timing::look_owed(arena, realm) || arena.realm_document(realm).is_some_and(|doc| arena.has_scroll_events(doc)) || arena.autofocus.pending_in(arena, realm) || arena.lazy_frames_unseen(realm)
}

// __dom.nextTimerDelay() -> the time, on its clock, to the next work the calling realm's event loop has due — 0 for a
// rendering update requested (`rendering_requested`), else its earliest timer's, or a frame an animation its style engine runs is due —
// and its frames', whose tasks its event loop runs too (`agentNext`), the earliest of them; -1 for none. What the host's
// fast-forward goes as far as, a far-future timer left parked.
fn next_timer_delay(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    crate::csp::collect(scope);
    let cid = realm_id(scope);
    let mut pending = vec![cid];
    let mut min = f64::INFINITY;
    while let Some(realm) = pending.pop() {
        let arena = &dom(scope).arena;
        if arena.is_dropped(realm) {
            continue;
        }
        let Some(state) = arena.realm_state(realm) else { continue };
        // (…a rendering update the page needs — an animation frame callback, the observations a change or a scroll owes, a
        // scroll's events, a focus fix-up, an autofocus candidate, a CSS image's decode — due at the next rendering
        // opportunity, which the host steps to frame by frame: a driver's scroll's IntersectionObserver entries come a
        // frame after it, as a browser's do, not at the end of a poll's step)
        if rendering_requested(arena, realm) {
            return rv.set_double(0.0);
        }
        if let Some(&(Due(due), ..)) = state.timers.order.first() {
            min = min.min(due - arena.event_loop.clock);
        }
        pending.extend(arena.stepped_realms(realm));
        if let Some(delay) = crate::animation_ops::next_frame_delay_of(scope, realm) {
            min = min.min(delay);
        }
    }
    rv.set_double(if min == f64::INFINITY { -1.0 } else { min.max(0.0) });
}

// __dom.timerOnceAwaited() -> whether the calling realm has a timer set that runs once, past a Soft Update's, which is the
// platform's: what may be the coming of something it waits on, where one that repeats is a poll.
fn timer_once_awaited(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let state = dom(scope).arena.realm_state(cid);
    let own = usize::from(state.and_then(|s| s.service_worker.as_ref()).is_some_and(|g| g.soft_update_coming()));
    let timers = state.map(|s| &s.timers);
    let once = timers.map_or(0, |t| t.by_key.values().filter(|timer| timer.period.is_none()).count());
    rv.set_bool(once > own);
}

// __dom.timersQueuedBy(mark, inTurn) -> how many tasks of the event loop's queued by `mark` (`task_mark`'s number) are due
// now, still to run — none `BEHIND`, `inTurn`; __dom.timerNextQueuedBy(mark, inTurn) -> whether its next task is one of
// them (`queued_count`).
fn timers_queued_by(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mark = args.get(0).number_value(scope).unwrap_or(0.0) as u64;
    let in_turn = args.get(1).is_true();
    let arena = &mut dom(scope).arena;
    let clock = arena.event_loop.clock;
    rv.set_uint32(arena.queued_count((mark, clock), in_turn));
}
fn timer_next_queued_by(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mark = args.get(0).number_value(scope).unwrap_or(0.0) as u64;
    let in_turn = args.get(1).is_true();
    let arena = &mut dom(scope).arena;
    let clock = arena.event_loop.clock;
    rv.set_bool(arena.next_queued_by((mark, clock), in_turn));
}

// __dom.agentNext(limit) -> the realm whose task the event loop runs next, where one falls due by `limit` — the task due
// first of all its realms' (`agent_first`), which that realm's `timerNext` takes, the clock moved on to when it falls due
// — or -1 for none.
fn agent_next(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    crate::csp::collect(scope);
    let limit = args.get(0).number_value(scope).unwrap_or(f64::INFINITY);
    let Some(((Due(due), ..), realm)) = dom(scope).arena.agent_first().filter(|&((Due(due), ..), _)| due <= limit) else {
        return rv.set_int32(-1);
    };
    move_clock(scope, due);
    rv.set_int32(realm);
}

// What another agent sent a realm — a message on any channel, a service worker's answer — run at the time it was sent at
// (its sender's clock as it sent it, before any offset), among the event loop's own work, by that time — in ONE queue of the
// realm's, which waits for what another realm of the agent's has waiting of an earlier time (`earlier_elsewhere`: a message
// a frame's worker sent at 50 ran after the page's own worker's of 100, both having waited for the page's 20 ms timer):
// each runs once no task of its event loop falls due on its virtual clock before it — any realm's of the agent: the
// message's task is queued on the receiver's event loop (HTML "queue a global task" on the posted message task source of
// the target's global), which runs the tasks of the page and its frames in the order they fall due, a frame's 40 ms timer
// before the page's message from a worker sent at 45 — judged against the realm's own time (agent_clock.rs `own_now`), no
// lift an earlier message put on its clock — nor was to run by then, by the time it was set for (`turn_due`) — those running
// first, at their own times, the queue waiting behind them one timer's due at a time; then at once, its clock held at that time (`clockAtLeast`) until its virtual clock passes it. A
// worker's 1 s computation answered the page ahead of the page's `setTimeout(…, 300)` and `(…, 600)`, its `Date` lifted
// by it for good; and with two senders waiting, each saw the other's turn in the queue as a timer of the page's, or the
// clock the other had lifted, and ran ahead of the page's timers. The virtual clock moves only to the realm's own due
// times, the same every run: what the senders' scripts took, real time, moves no task of the realm's. Per key (a
// worker's, a port's, a channel's, a request's) in the order they came: one is run no earlier than one of its key before
// it.
// (…each by the number the bindings gave it, which keep what it runs (timers.js `atItsTime`), in order of their time, then
// of their arrival — put at the tail, mostly, as they come in order — a storm of 40,000 messages sorted the whole queue at
// each arrival and scanned it at each run: 8.9 s — with each key's last time and how many of it wait, which a key's next
// one is run no earlier than; and whether a turn of the queue's is queued on the event loop, which runs it on as it
// comes, and the time to it)
// (…and, of the realm's requests a service worker answers, the time each was asked at, by its fetch id, which its answer
// lands at the time it took from: `swAnswered`)
#[derive(Default)]
pub(crate) struct Crossings {
    queue: std::collections::VecDeque<(f64, std::rc::Rc<CrossingKey>, f64)>,
    keys: HashMap<std::rc::Rc<str>, std::rc::Rc<CrossingKey>>,
    turn: bool,
    turn_delay: f64,
    asked: FxHashMap<u32, f64>,
}

// A key with crossings waiting: its name, its last one's time and how many there are. (…each waiting crossing holding it,
// so a storm of one key's — a worker's messages — looks it up once a message, as it comes, with no string made.)
struct CrossingKey {
    name: std::rc::Rc<str>,
    last: std::cell::Cell<f64>,
    waiting: std::cell::Cell<u32>,
}

// __dom.crossingAdd(key, at, id) -> what to run now, as `crossingNext` answers it: crossing `id`, sent by `key`'s sender at
// `at` (on the agent's `Date` scale, as a message's wire carries it — agent_clock.rs `agent_shift_of` — 0 for no time), put
// in the calling realm's crossing queue — nothing while a turn of it is queued, which runs it in its order; -1 where the
// realm's context is gone, which runs nothing again: the crossing dropped.
fn crossing_add(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let at = args.get(1).number_value(scope).unwrap_or(0.0);
    let id = args.get(2).number_value(scope).unwrap_or(0.0);
    let cid = realm_id(scope);
    let d = dom(scope);
    // (…nothing for a realm whose context is gone: `next_crossing`)
    if d.arena.context_gone(cid) {
        return rv.set_double(-1.0);
    }
    // (…one that comes to a queue with nothing waiting nor a turn queued, its key's none — the common case — run now or
    // queued alone, its turn queued with it, the queue's head as `next_crossing` would take it)
    let crossings = &mut d.arena.enter(cid).crossings;
    let alone = crossings.queue.is_empty() && !crossings.turn;
    if alone {
        let when = if at > 0.0 { at } else { 0.0 };
        match turn_due(d, cid, when) {
            None => {
                crossing_arrives(scope, cid, when);
                return rv.set_double(id);
            }
            Some(delay) => {
                let crossings = &mut d.arena.enter(cid).crossings;
                crossings.turn = true;
                crossings.turn_delay = delay;
                rv.set_double(0.0);
            }
        }
    }
    let mut buffer = [std::mem::MaybeUninit::uninit(); 64];
    let name = args.get(0).to_string(scope).map(|k| k.to_rust_cow_lossy(scope, &mut buffer)).unwrap_or_default();
    let crossings = &mut dom(scope).arena.enter(cid).crossings;
    let key = match crossings.keys.get(&*name) {
        Some(key) => key.clone(),
        None => {
            let name: std::rc::Rc<str> = name.as_ref().into();
            let key = std::rc::Rc::new(CrossingKey { name: name.clone(), last: Default::default(), waiting: Default::default() });
            crossings.keys.insert(name, key.clone());
            key
        }
    };
    let when = if at > key.last.get() { at } else { key.last.get() };
    key.last.set(when);
    key.waiting.set(key.waiting.get() + 1);
    // (…at the tail, as they come in order, mostly)
    if crossings.queue.back().is_none_or(|&(w, ..)| w <= when) {
        crossings.queue.push_back((when, key, id));
    } else {
        let at = crossings.queue.partition_point(|&(w, ..)| w <= when);
        crossings.queue.insert(at, (when, key, id));
    }
    if !alone && !crossings.turn {
        next_crossing(scope, cid, &mut rv);
    }
}

// Where a crossing at `when` is to wait for a task of the event loop's that is to run before it, or for another realm's
// crossing of an earlier time: the time to that task, or to the turn of that realm's queue, at which a turn of the
// queue's is to be queued — none where it runs now. A task is to run before it that was to run by `when` on the page's own
// clock (`Timer::ready`), not that falls due by then on the virtual clock: that one has none of the scripts' time in it, and
// a page at work for 80 ms as it had set its timers took its worker's message of 30 ms ahead of a zero timer, and of 120
// ahead of a 100 ms one, by how fast the machine ran it (Chrome 159 and Firefox 162: each in its order).
fn turn_due(d: &mut crate::dom::Dom, cid: i32, when: f64) -> Option<f64> {
    let now = d.arena.event_loop.clock;
    if let Some(turn) = d.arena.earlier_elsewhere(cid, when) {
        return Some(if turn > now { turn - now } else { 0.0 });
    }
    if when <= 0.0 {
        return None;
    }
    let own = crate::agent_clock::own_now(d, cid) + crate::agent_clock::agent_shift_of(d, cid);
    if !bring_on_ready(d, own, when) {
        return None;
    }
    let ((Due(next), ..), _) = d.arena.agent_first_task()?;
    Some(if next > now { next - now } else { 0.0 })
}
// Whether a task of the event loop's was to run by `when`, its clock at `own`, both on the agent's `Date` scale: those
// that were brought on, on the virtual clock, where waiting for them there would hold the crossing back past what is to
// run after it. What is overdue runs now, all of it, in the order it was to — after 1.2 s of work a 1 s timer had its last
// second to wait there, and a 500 ms one set as the work was done, an AbortSignal's, came before the answer of a service
// worker that took no time. The first one to come, where a task that is to run after the crossing falls due sooner, runs as
// much later as it has left. What was to run after the crossing keeps its time there: what the scripts took, real time,
// moves none of that.
fn bring_on_ready(d: &mut crate::dom::Dom, own: f64, when: f64) -> bool {
    let realms: Vec<(i32, f64)> = if d.arena.page_alone() { vec![0] } else { d.arena.event_loop_realms() }
        .into_iter()
        .map(|realm| (realm, crate::agent_clock::agent_shift_of(d, realm)))
        .collect();
    if bring_on_overdue(d, &realms, own, when.min(own)) {
        return true;
    }
    let mut first: Option<(f64, i64, i32)> = None;
    for &(realm, shift) in &realms {
        let Some((ready, key)) = d.arena.timers_of(realm).and_then(Timers::first_ready) else { continue };
        if ready + shift <= first.map_or(when, |(earliest, ..)| earliest) {
            first = Some((ready + shift, key, realm));
        }
    }
    let Some((ready, key, realm)) = first else { return false };
    let Some(((Due(next), .., next_key), next_realm)) = d.arena.agent_first_task() else { return false };
    let next_ready = d.arena.timers_of(next_realm).and_then(|t| t.by_key.get(&next_key)).map_or(f64::INFINITY, |t| t.ready);
    let due = next.min(d.arena.event_loop.clock + (ready - own).ceil());
    if next_ready + crate::agent_clock::agent_shift_of(d, next_realm) > when {
        if let Some(timers) = d.arena.timers_of(realm).filter(|t| t.by_key.get(&key).is_some_and(|t| t.due > due)) {
            timers.set_due(key, due);
            d.arena.event_loop.changed();
        }
    }
    true
}
// Whether a task of `realms` (each with its shift to the agent's scale) was to run by `until`, no later than their clock
// now, `own`. Those the virtual clock has not come to are due as long before now as they are overdue; and, for them to
// take their places among the tasks due already, so is each of these — but no sooner than the one before it, as they are
// in an order of their own: a message on a channel, a script's load, behind a zero timer set after it.
fn bring_on_overdue(d: &mut crate::dom::Dom, realms: &[(i32, f64)], own: f64, until: f64) -> bool {
    let now = d.arena.event_loop.clock;
    let mut waits = false;
    let mut late: Vec<(f64, i64, i32)> = Vec::new();
    for &(realm, shift) in realms {
        let Some(timers) = d.arena.timers_of(realm) else { continue };
        timers.first_ready();
        for &(Due(ready), key) in timers.by_ready.iter().flatten().take_while(|(Due(ready), _)| ready + shift <= until) {
            waits = true;
            if timers.by_key.get(&key).is_some_and(|t| t.due > now) {
                late.push((ready + shift, key, realm));
            }
        }
    }
    if late.is_empty() {
        return waits;
    }
    let mut due = Vec::new();
    for &(realm, shift) in realms {
        let Some(timers) = d.arena.timers_of(realm) else { continue };
        due.extend(timers.order.iter().take_while(|(Due(due), ..)| *due <= now).filter_map(|&place| Some((place, timers.by_key.get(&place.3)?.ready + shift, realm))));
    }
    due.sort_unstable_by_key(|&(place, ..)| place);
    let mut at = f64::NEG_INFINITY;
    let placed = due.into_iter().map(|((.., key), ready, realm)| {
        at = at.max(ready.min(own));
        (at, key, realm)
    });
    for (ready, key, realm) in placed.chain(late) {
        if let Some(timers) = d.arena.timers_of(realm) {
            timers.set_due(key, now - (own - ready));
        }
    }
    d.arena.event_loop.changed();
    true
}

// __dom.crossingNext(turnEnds) -> the calling realm's crossing queue's next to run, now: its head's number, taken, the
// realm's clock held at its time (agent_clock.rs `clockAtLeast`) — or 0 where a task of the event loop's is to run before
// it (`turn_due`), or another realm's queue holds an earlier one, a turn of the queue's to be queued
// (timers.js `runCrossings`) at the time to that task, or that queue's turn (`crossingTurnDelay`): due with it, after
// those due with it — no other turn of a queue's one it waits for (`agent_first_task`): two realms' queues, each seeing
// the other's turn due now, queued theirs again at one instant ever after. Undefined for an empty queue. `turnEnds`:
// called by a turn of it, which is over.
fn crossing_next(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let turn_ends = args.get(0).is_true();
    let cid = realm_id(scope);
    if turn_ends {
        dom(scope).arena.enter(cid).crossings.turn = false;
    }
    next_crossing(scope, cid, &mut rv);
}
fn next_crossing(scope: &mut v8::PinScope<'_, '_>, cid: i32, rv: &mut v8::ReturnValue<'_, v8::Value>) {
    let d = dom(scope);
    // (…none of a realm whose context is gone — a frame a crossing of its own removed, the step it runs in under way: its
    // document is no longer fully active, what waits in its queue let go of, as Chrome and Firefox run none of it)
    if d.arena.context_gone(cid) {
        if let Some(arena) = d.arena.enter_known(cid) {
            arena.crossings.queue.clear();
            arena.crossings.keys.clear();
        }
        return;
    }
    let crossings = &mut d.arena.enter(cid).crossings;
    let Some(&(when, ..)) = crossings.queue.front() else { return };
    if let Some(delay) = turn_due(d, cid, when) {
        let crossings = &mut d.arena.enter(cid).crossings;
        crossings.turn = true;
        crossings.turn_delay = delay;
        return rv.set_double(0.0);
    }
    let crossings = &mut d.arena.enter(cid).crossings;
    let Some((_, key, id)) = crossings.queue.pop_front() else { return };
    key.waiting.set(key.waiting.get() - 1);
    if key.waiting.get() == 0 {
        crossings.keys.remove(&key.name);
    }
    crossing_arrives(scope, cid, when);
    rv.set_double(id);
}

// A crossing at `when` runs in realm `cid`: the agent's clock held at its time (agent_clock.rs `clockAtLeast`) — the
// animations and transitions that waited on a frame started first, where one falls before it (timers.js
// `startAnimations`): they run from the time they were made at, not from the message's.
fn crossing_arrives(scope: &mut v8::PinScope<'_, '_>, cid: i32, when: f64) {
    if when <= 0.0 {
        return;
    }
    let d = dom(scope);
    let when = when - crate::agent_clock::agent_shift_of(d, cid);
    if crate::agent_clock::leads_to(d, cid, when).is_some_and(|to| d.arena.event_loop.passes_frame(to)) {
        crate::dom::call_host_step(scope, "startAnimations", &[]);
    }
    crate::agent_clock::hold(dom(scope), cid, when);
}

// __dom.crossingTurnDelay() -> the time to the turn of the calling realm's crossing queue that `crossingNext` last asked
// for.
fn crossing_turn_delay(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_double(dom(scope).arena.enter(cid).crossings.turn_delay);
}

// __dom.agentReady() -> whether the event loop has work to run now: an animation frame callback requested of any of its
// documents (it runs in the step's rendering update), or a task due — without the first a worker's requestAnimationFrame
// with no timer beside it would never fire.
fn agent_ready(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    crate::csp::collect(scope);
    if frames_owed(scope, false) {
        return rv.set_bool(true);
    }
    let arena = &dom(scope).arena;
    let clock = arena.event_loop.clock;
    rv.set_bool(arena.agent_first().is_some_and(|((Due(due), ..), _)| due <= clock));
}

// __dom.agentFramesOwed(animations) -> whether a rendering update is owed to a document of the event loop's: an animation
// frame callback requested, a scroll event pending its scroll steps — and, with `animations`, an animation its style
// engine runs waiting on a frame now.
fn agent_frames_owed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let animations = args.get(0).is_true();
    rv.set_bool(frames_owed(scope, animations));
}
fn frames_owed(scope: &mut v8::PinScope<'_, '_>, animations: bool) -> bool {
    let requested = dom(scope).arena.renders_owed();
    if requested || !animations {
        return requested;
    }
    let realms = dom(scope).arena.event_loop_realms();
    realms.into_iter().any(|r| crate::animation_ops::frame_due(scope, r))
}

// The event loop's rendering opportunities, as a step takes them (timers.js `runLoopStepBody`): one a frame's interval
// after the last rendering update ran (`EventLoop::rendered`), now at the earliest — HTML's event loop: a task, its
// microtask checkpoint, then a rendering opportunity. (The time a frame's interval after the last ran, none before the
// first.)
impl EventLoop {
    fn next_frame(&self) -> f64 {
        self.rendered.map_or(f64::NEG_INFINITY, |at| at + FRAME_INTERVAL_MS)
    }
    // Whether a rendering opportunity falls on the way to `to`, where a message is about to lead it: the frame a browser
    // renders as its sender is busy — counted from now where one does.
    fn passes_frame(&mut self, to: f64) -> bool {
        let now = self.now();
        let passes = to > now && to >= self.next_frame().max(self.framed + FRAME_INTERVAL_MS);
        if passes {
            self.framed = now;
        }
        passes
    }
    // A new page's, led nowhere.
    pub(crate) fn lead_ends(&mut self) {
        (self.led, self.framed) = (0.0, 0.0);
    }
}

// The steps of HTML's "update the rendering" the engine runs, by the code the bindings run each with in a document's
// realm (timers.js `renderSteps`), and the order it runs them in — each step for every document of the event loop, in
// tree order, before the next (`RENDER_ORDER`; HTML §8.1.7.3 step 6 on: "For each doc of docs, …").
const RENDER_AUTOFOCUS: u8 = 0; // "flush autofocus candidates", of a top-level document
const RENDER_RESIZE: u8 = 1; // "run the resize steps"
const RENDER_SCROLL: u8 = 2; // "run the scroll steps": the pending scroll and scrollend events
const RENDER_MEDIA: u8 = 3; // "evaluate media queries and report changes"
const RENDER_ANIMATIONS: u8 = 4; // "update animations and send events"
const RENDER_FRAMES: u8 = 5; // "run the animation frame callbacks"
const RENDER_STYLE: u8 = 6; // the style update after them
const RENDER_COMMIT: u8 = 7; // …the animations made since the timeline moved started at its time, their signals sent
const RENDER_RESOURCES: u8 = 8; // …and the CSS images and font faces the styled content needs fetched
const RENDER_RESIZE_OBSERVERS: u8 = 9; // the resize observations' loop
const RENDER_FOCUS_FIXUP: u8 = 10; // the focus fixup
const RENDER_INTERSECTION: u8 = 11; // the lazy loads, then "run the update intersection observations steps"
const RENDER_MUTATIONS: u8 = 12; // a backstop delivery of the mutation records still queued
// …and what comes after them: a microtask checkpoint, once, then each document's update ended.
const RENDER_CHECKPOINT: u8 = 13;
const RENDER_END: u8 = 14;
const RENDER_REVEAL: u8 = 15; // "reveal": the document's first update, before the rest of it
const RENDER_FULLSCREEN: u8 = 16; // "run the fullscreen steps", after the animations'
const RENDER_CANVASES: u8 = 17; // what an OffscreenCanvas drew pushed to the `<canvas>` that shows it
const RENDER_VIEW_TRANSITION: u8 = 18; // "perform pending transition operations"
const RENDER_POINTER: u8 = 19; // the look at what is under a pointer that stays, on the layout before the update's own
const RENDER_PAINT: u8 = 20; // "mark paint timing"
const RENDER_STEPS: i32 = 32; // …the room a step has beside its realm's number (`render_next`)
const RENDER_ORDER: [u8; 19] = [
    RENDER_REVEAL,
    // (…as Chrome has it, ahead of the scroll events and the animation frame callbacks: what those change is the next update's)
    RENDER_POINTER,
    RENDER_AUTOFOCUS,
    RENDER_RESIZE,
    // (…before the animation frame callbacks and the intersection observations: Chrome, on a page that scrolls with an
    // animation frame callback pending, fires `scroll`, `scrollend`, then the callback, then the IO callback — and what
    // the callbacks of an update scrolled waits for the next one's: a scroll in an animation frame callback fires after
    // that update's intersection observer callbacks, before the next frame's callbacks)
    RENDER_SCROLL,
    RENDER_MEDIA,
    RENDER_ANIMATIONS,
    RENDER_FULLSCREEN,
    RENDER_FRAMES,
    // (…what the callbacks drew with it: HTML's "update the rendering … to reflect the current state" comes after them. Chrome
    // pushes it as late, Firefox as it is drawn)
    RENDER_CANVASES,
    RENDER_STYLE,
    RENDER_COMMIT,
    RENDER_RESOURCES,
    RENDER_RESIZE_OBSERVERS,
    // (…before the intersection observations, which see the layout its listeners leave)
    RENDER_FOCUS_FIXUP,
    RENDER_VIEW_TRANSITION,
    RENDER_INTERSECTION,
    RENDER_MUTATIONS,
    RENDER_PAINT,
];

// A rendering update under way: the documents' realms it took as its steps began (`agentRealms`, in tree order) and where it
// is in them — `step` an index into `RENDER_ORDER`, past it the checkpoint and the ends — and whether its first step has
// been named; and the realms of those it started an animation in, a transform's looked at under a pointer that stays as it
// starts, which is told nothing of where it goes (`render_ends`). One begun in another's step (a spin of the event loop a
// callback ran) is on top of it until it ends.
pub(crate) struct RenderUpdate {
    realms: Vec<i32>,
    animated: Vec<i32>,
    step: usize,
    realm: usize,
    stepping: bool,
}

impl EventLoop {
    // Whether the rendering update is at its "update animations and send events" for a document of another realm than
    // `realm`: what is asked of `realm`'s then is that one's viewport, its frame's, and no script of its own reads it.
    pub(crate) fn animates_another(&self, realm: i32) -> bool {
        self.renders.last().is_some_and(|u| {
            RENDER_ORDER.get(u.step) == Some(&RENDER_ANIMATIONS) && u.realm.checked_sub(1).and_then(|at| u.realms.get(at)).is_some_and(|&at| at != realm)
        })
    }
}

impl RenderUpdate {
    // The next step and the realm it runs in, none once its documents' updates have all ended.
    fn advance(&mut self) -> Option<(i32, u8)> {
        let ends = RENDER_ORDER.len() + 1;
        loop {
            if self.step == RENDER_ORDER.len() {
                self.step += 1;
                return Some((0, RENDER_CHECKPOINT));
            }
            if self.step > ends {
                return None;
            }
            let Some(&realm) = self.realms.get(self.realm) else {
                self.step += 1;
                self.realm = 0;
                continue;
            };
            self.realm += 1;
            let step = if self.step == ends { RENDER_END } else { RENDER_ORDER[self.step] };
            return Some((realm, step));
        }
    }
}

// Whether `step` has anything to do in `realm`'s document now — where the engine can tell, as each comes: what an
// earlier step ran (a resize listener's animation frame callback, a callback's scroll) is the later one's to take.
fn render_step_due(scope: &mut v8::PinScope<'_, '_>, realm: i32, step: u8) -> bool {
    let arena = &dom(scope).arena;
    match step {
        // (…none where a frame is running already: an update begun under one of its callbacks)
        RENDER_FRAMES => arena.realm_state(realm).is_some_and(|s| !s.timers.frames.is_empty() && s.timers.running.is_empty()),
        RENDER_VIEW_TRANSITION => arena.realm_state(realm).is_some_and(|s| s.view_transition.is_some()),
        RENDER_FULLSCREEN => arena.owes_fullscreen_events(realm),
        RENDER_CANVASES => arena.realm_state(realm).is_some_and(|s| !s.timers.canvases_owed.is_empty()),
        RENDER_POINTER => crate::pointer::under_pointer(arena, realm) && pointer_look_due(scope, realm),
        RENDER_SCROLL => arena.realm_document(realm).is_some_and(|doc| arena.has_scroll_events(doc)),
        // (…none where the realm has no `matchMedia` list, nor an image that selects among sources, or the screen they ask
        // of has not moved since their last)
        RENDER_MEDIA => {
            let d = dom(scope);
            d.arena.images_react_due(realm) || d.arena.realm_state(realm).is_some_and(|s| d.media_query_lists.due(realm, s.generations.get(crate::dom::GEN_MEDIA)))
        }
        // (…those made since the update moved the timeline: what its animation frame callbacks or its style update made,
        // pending until a frame starts them — animations.rs `commit_pending` — and a scroll-driven timeline whose range that moved)
        RENDER_COMMIT => dom(scope).styles.contains_key(&realm) && (crate::animation_ops::frame_due(scope, realm) || crate::scroll_timelines::in_use(scope, realm)),
        // (…once, and none before there is a body to render — HTML: a document that "allows adding render-blocking elements"
        // may keep from being rendered — nor of a hidden document, which is no document of the update's)
        RENDER_REVEAL => arena.realm_document(realm).is_some_and(|doc| {
            let lifecycle = arena.document_states.lifecycle(doc);
            !lifecycle.revealed
                && (lifecycle.ready != crate::document_lifecycle::READY_LOADING || arena.body_element(doc).is_some())
                && arena.get(doc).is_some_and(|n| n.state & crate::dom::STATE_HIDDEN == 0)
        }),
        RENDER_PAINT => crate::paint_timing::update_due(scope, realm),
        _ => true,
    }
}

// Whether what the pointer is on in realm `realm`'s document is to be looked for in this update: a look was asked for
// (pointer.rs `owe_look`), what was there is out of the document, or the page or an animation asked for the update (`frames_owed`) — which a change observations are owed for alone
// did not.
fn pointer_look_due(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> bool {
    look_owed(&dom(scope).arena, realm) || frames_owed(scope, true)
}
fn look_owed(arena: &crate::dom::RealmArena, realm: i32) -> bool {
    arena.realm_state(realm).is_some_and(|s| s.generations.get(crate::dom::GEN_OBSERVATIONS) & crate::observations::POINTED != 0)
}

// The style engines of `realms` told the rendering update has begun, or ended (`Animations::in_update`): what its
// steps' style flushes make before its "update animations and send events" is its own.
fn set_in_update(scope: &mut v8::PinScope<'_, '_>, realms: &[i32], in_update: bool) {
    let styles = &mut dom(scope).styles;
    for realm in realms {
        if let Some(engine) = styles.get_mut(realm) {
            engine.web_animations.in_update = in_update;
        }
    }
}

// __dom.renderBegins() — a rendering update of the event loop's runs now.
fn render_begins(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let event_loop = &mut dom(scope).arena.event_loop;
    event_loop.rendered = Some(event_loop.now());
    event_loop.renders.push(RenderUpdate { realms: Vec::new(), animated: Vec::new(), step: 0, realm: 0, stepping: false });
}

// __dom.renderNext() -> the next step of the rendering update begun last, packed as `realm * RENDER_STEPS + step`, or -1
// once it is over — a step with nothing to do passed by. Its documents are taken, and their style engines are in it, from its
// first step on: the microtask checkpoint before that is the last task's (HTML computes "docs" after it), whose style
// flushes make what a task makes (css.rs `fresh`), and a frame it inserts is one of them.
fn render_next(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    if dom(scope).arena.event_loop.renders.last().is_some_and(|u| !u.stepping) {
        // (…but one whose "rendering is suppressed for view transitions")
        let mut realms = dom(scope).arena.agent_realms();
        realms.retain(|&realm| !dom(scope).arena.rendering_held(realm));
        set_in_update(scope, &realms, true);
        if let Some(update) = dom(scope).arena.event_loop.renders.last_mut() {
            update.realms = realms;
            update.stepping = true;
        }
    }
    loop {
        let Some((realm, step)) = dom(scope).arena.event_loop.renders.last_mut().and_then(RenderUpdate::advance) else {
            return rv.set_int32(-1);
        };
        if render_step_due(scope, realm, step) {
            // (…the focus fixup named, the one owed it taken: what it owes is the update's own now)
            if step == RENDER_FOCUS_FIXUP
                && let Some(state) = dom(scope).arena.realm_state_mut(realm)
            {
                state.timers.focus_fixup_owed = false;
            }
            if step == RENDER_COMMIT
                && let Some(update) = dom(scope).arena.event_loop.renders.last_mut()
            {
                update.animated.push(realm);
            }
            // (…and the document revealed from here on)
            if step == RENDER_REVEAL
                && let Some(doc) = dom(scope).arena.realm_document(realm)
            {
                let arena = &mut dom(scope).arena;
                arena.document_states.lifecycle_mut(doc).revealed = true;
                let at = crate::agent_clock::perf_now(dom(scope), realm);
                if let Some(state) = dom(scope).arena.realm_state_mut(realm) {
                    state.paint_timing.first_rendered = Some(at);
                }
            }
            return rv.set_int32(realm * RENDER_STEPS + i32::from(step));
        }
    }
}

// __dom.renderEnds() — the rendering update begun last is over, however it ended: its documents' style engines out of
// it, but those an update it was begun under holds, which goes on — and what they changed themselves asking for no other
// update to look under the pointer at (pointer.rs `still_op`), but a transform's animation it started.
fn render_ends(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let renders = &mut dom(scope).arena.event_loop.renders;
    let Some(update) = renders.pop() else { return };
    let done: Vec<i32> = update.realms.into_iter().filter(|r| !renders.iter().any(|u| u.stepping && u.realms.contains(r))).collect();
    let arena = &mut dom(scope).arena;
    for &realm in &done {
        if let Some(st) = arena.realm_state_mut(realm) {
            crate::pointer::looked(st);
        }
    }
    for realm in update.animated {
        if dom(scope).styles.get(&realm).is_some_and(|engine| engine.animates_transform()) {
            crate::pointer::owe_look(scope, realm);
        }
    }
    set_in_update(scope, &done, false);
}

// __dom.stepRenderOwed(limit, animations) -> whether the step takes a rendering update before the next task, one due later
// within `limit`: at the first rendering opportunity one is owed at (`update_owed_at`), where that comes before the task, the
// clock moved on to it. What a task — or a rendering update's own callbacks — queued for the next frame, an animation frame
// callback, the events of an animation it cancelled, or of one the style it changed starts, is never put off behind a
// timer due later than that frame; nor is what a running animation comes to on the way there.
fn step_render_owed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let limit = args.get(0).number_value(scope).unwrap_or(f64::INFINITY);
    let animations = args.get(1).is_true();
    let arena = &dom(scope).arena;
    let Some(((Due(due), ..), _)) = arena.agent_first() else { return };
    let opportunity = arena.event_loop.clock.max(arena.event_loop.next_frame());
    if due <= opportunity || due > limit {
        return rv.set_bool(false);
    }
    let Some(at) = update_owed_at(scope, opportunity, animations).filter(|&at| at < due) else { return rv.set_bool(false) };
    move_clock(scope, at);
    rv.set_bool(true);
}
// The time of the first rendering update owed at `opportunity` or later: there for what waits on a frame (`frames_owed`)
// and — `animations`, where the style engine runs them — for a style change no flush has seen, which may start one; else
// where a running animation has an event to send or ends.
fn update_owed_at(scope: &mut v8::PinScope<'_, '_>, opportunity: f64, animations: bool) -> Option<f64> {
    if frames_owed(scope, false) {
        return Some(opportunity);
    }
    if !animations {
        return None;
    }
    let mut realms = dom(scope).arena.event_loop_realms().into_iter();
    let restyles = |d: &crate::dom::Dom, realm: i32| !d.arena.rendering_held(realm) && d.styles.get(&realm).is_some_and(|engine| engine.changed_since_styled(&d.arena));
    if realms.any(|realm| restyles(dom(scope), realm)) {
        return Some(opportunity);
    }
    let delay = crate::animation_ops::next_frame_delay(scope)?;
    Some(opportunity.max(dom(scope).arena.event_loop.clock + delay))
}

// __dom.stepRenderAt(limit) -> whether the step takes a rendering update where it has no task due within `limit`: at the
// next rendering opportunity, which the clock is moved on to — none where the budget ends before it (a step that
// yielded, one of no budget, one its clock was pinned short of the next frame): at most one a frame's interval, across
// steps — a rAF loop queuing a 1 ms timer every frame ran its frames 1 ms apart and starved every later timer.
fn step_render_at(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let limit = args.get(0).number_value(scope).unwrap_or(f64::INFINITY);
    let event_loop = &dom(scope).arena.event_loop;
    let at = event_loop.clock.max(event_loop.next_frame());
    if !(at <= limit) {
        return rv.set_bool(false);
    }
    move_clock(scope, at);
    rv.set_bool(true);
}

// __dom.stepRendered() -> whether a rendering update ran at this instant: a step yielding at a settle change runs one
// first, where none did.
fn step_rendered(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let event_loop = &dom(scope).arena.event_loop;
    rv.set_bool(event_loop.rendered == Some(event_loop.now()));
}

// __dom.stepLookAt(limit) -> whether a look at what is under the pointer is owed (pointer.rs `owe_look`), the clock moved on to
// the next rendering opportunity for it, within `limit`: a transition the step's update started is looked at as it starts, not
// as far into it as the step ends.
fn step_look_at(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let limit = args.get(0).number_value(scope).unwrap_or(f64::INFINITY);
    let arena = &dom(scope).arena;
    let at = arena.event_loop.clock.max(arena.event_loop.next_frame());
    let owed = at <= limit && arena.event_loop_realms().into_iter().any(|realm| !arena.rendering_held(realm) && look_owed(arena, realm));
    if owed {
        move_clock(scope, at);
    }
    rv.set_bool(owed);
}

// __dom.stepAnimFrameAt(limit) -> whether an animation the style engine runs in any of the event loop's realms needs a
// frame later than now, within `limit` (`animation_ops::next_frame_delay_of`), the clock moved on to it: the frame at
// which a transition reaches its end is the one that sends its `transitionend` and settles its `finished`, and a step
// that rendered only at its start and then moved the clock past the end never rendered it. None on a page that is
// drawing frames of its own (a queued animation frame callback): its next frame comes anyway, and one between its frames
// would run its callbacks off their cadence.
fn step_anim_frame_at(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let limit = args.get(0).number_value(scope).unwrap_or(f64::INFINITY);
    if frames_owed(scope, false) {
        return rv.set_bool(false);
    }
    let delay = crate::animation_ops::next_frame_delay(scope);
    let now = dom(scope).arena.event_loop.clock;
    let Some(delay) = delay.filter(|&d| d > 0.0 && now + d <= limit) else { return rv.set_bool(false) };
    move_clock(scope, now + delay);
    rv.set_bool(true);
}

// __dom.stepPin(limit, animations) — the clock moved on to where the step leaves it: `limit`, so a follow-up step
// reflects the virtual time elapsed even where it was idle — but no later than a task its last rendering update queued
// within it (an animation frame callback's `setTimeout(…, 50)`), which the next step then runs at its time, not late; nor
// than the frame owed before it (`stepRenderOwed`) — the events of an animation that callback cancelled — which the next
// step renders first.
fn step_pin(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let limit = args.get(0).number_value(scope).unwrap_or(f64::INFINITY);
    let animations = args.get(1).is_true();
    let arena = &dom(scope).arena;
    let now = arena.event_loop.clock;
    let next_frame = arena.event_loop.next_frame();
    let queued = arena.agent_first().map(|((Due(due), ..), _)| due).filter(|&due| due > now && due < limit);
    let pin = match queued {
        None => limit,
        Some(queued) if frames_owed(scope, animations) => now.max(queued.min(next_frame)),
        Some(queued) => queued,
    };
    move_clock(scope, pin);
}

// __dom.agentRealms() -> the realms of the documents of the event loop, in the order its rendering update takes them
// (navigables.rs `agent_realms`).
fn agent_realms(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realms = dom(scope).arena.agent_realms();
    rv.set(crate::navigables::realm_array(scope, &realms));
}

// __dom.agentSettleGen() -> the event loop's settle generation: what moves with an observable change to any of its
// documents — a frame's listener reaching into its parent, a parent's task into a frame — and never back: its realms'
// generations summed, with those of the realms gone from it since, or begun anew, as they last stood (a frame removed
// as its parent changed took as much from a plain sum as the change added to it).
fn agent_settle_gen(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let arena = &mut dom(scope).arena;
    let mut now: FxHashMap<i32, u32> = FxHashMap::default();
    for realm in arena.event_loop_realms() {
        if let Some(state) = arena.realm_state(realm) {
            now.insert(realm, state.generations.get(crate::dom::GEN_SETTLE));
        }
    }
    let event_loop = &mut arena.event_loop;
    for (realm, &was) in &event_loop.settle_seen {
        if now.get(realm).is_none_or(|&g| g < was) {
            event_loop.settle_retired += u64::from(was);
        }
    }
    let sum = event_loop.settle_retired + now.values().map(|&g| u64::from(g)).sum::<u64>();
    event_loop.settle_seen = now;
    rv.set_double(sum as f64);
}

// __dom.swAsked(fetchId) — the calling realm's request `fetchId` is asked of its service worker now: the time it was asked
// at on its own clock (agent_clock.rs `own_now`, no hold of a message's in it), on the agent's `Date` scale, as a crossing
// takes a time.
fn sw_asked(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let d = dom(scope);
    let asked = crate::agent_clock::own_now(d, cid) + crate::agent_clock::agent_shift_of(d, cid);
    d.arena.enter(cid).crossings.asked.insert(id, asked);
}

// __dom.swAnswered(fetchId, spent, took) -> the time the answer to the calling realm's request `fetchId` is run at, in its
// crossing queue (timers.js `atItsTime`) — 0 for one not asked — the request let go of: the time it was asked at, and the
// time the worker spent on it after that (`spent`) — from when it was due to take it, so a service worker spinning 2 s on
// `Date.now()` in its fetch event answers 2 s on, whatever real time the page waited for it meanwhile, and one busy with
// an earlier event first after that one's time too — no less than the time from its event's dispatch (`took`). Lengths of
// time, which the worker's window's clock is none of: a time on it, carried to another window's page, held that page's
// clock at the first window's time — 28.9 s on, after the first ran a 30 s timer chain.
fn sw_answered(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let spent = args.get(1).number_value(scope).unwrap_or(0.0);
    let took = args.get(2).number_value(scope).unwrap_or(0.0);
    let cid = realm_id(scope);
    let asked = dom(scope).arena.enter(cid).crossings.asked.remove(&id);
    rv.set_double(asked.map_or(0.0, |asked| asked + if spent > took { spent } else { took }));
}

#[cfg(test)]
mod tests {
    use super::whole_ms_until;

    #[test]
    fn a_task_is_due_no_sooner_than_what_it_waits_for() {
        assert_eq!(whole_ms_until(100.0, 300.0), 200.0);
        assert_eq!(whole_ms_until(300.0, 300.0), 0.0);
        assert_eq!(whole_ms_until(301.0, 300.0), 0.0);
        assert_eq!(whole_ms_until(100.0, 163.7), 64.0);
        // (…whatever the clock's fraction rounds the sum to)
        for tenth in 0..100 {
            let clock = f64::from(tenth) * 0.1;
            let due_at = clock + 200.0;
            for asked in 0..200 {
                let now = clock + f64::from(asked);
                let ms = whole_ms_until(now, due_at);
                assert!(now + ms >= due_at && now + ms < due_at + 1.001 && ms.fract() == 0.0, "{now} {ms} {due_at}");
            }
        }
    }
}
