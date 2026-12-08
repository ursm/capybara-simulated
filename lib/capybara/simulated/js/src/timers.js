// Virtual clock + timer queue.
//
// Tests don't sleep; Ruby calls `drainTimers(N)` (`tick_real_time`)
// before each find / has_? so the virtual clock advances by however
// much wall-clock has actually elapsed between Capybara polls.
// `setTimersActive` (Ruby host fn) flips the side flag so
// `Driver#wait?` returns true while work is pending.

import { agentGlobal, forgetLastRecord, isCallable, platformMicrotask, runningCallbacks } from './webidl.js';
import { forgetLastAsked } from './node-identity.js';
import { forgetLastEventTarget } from './events.js';
import { hasObservers, hasQueuedRecords, deliverMutations, currentSettleGen } from './mutation-observer.js';
import { updateIntersectionObservations, updateResizeObservations } from './observers.js';
import { logThrew }                                        from './console.js';
import { animationNow, flushAnimationFrame } from './animation.js';
import {
  builtList, dom, eachChildRealm, hooksOf, hostNamespace, hostObject, hostSteps, listPush, newList, pageList,
  realmHooks, runScript, stepsOf
} from './engine.js';
import { reflectApply, reflectConstruct } from './intrinsics.js';

// Whether the realm's timers are active — the host's `setTimersActive`, told on every idle→active transition of a
// setTimeout, a clearTimeout or a drain's end — mirrored, so a source that only needs it ON asks the host only when it is
// off: on the isolate's MAIN realm, since every realm of it sets the one flag, its frames' and the windows it opened
// alike (a frame, or a popup, that cleared it left another window's own copy saying it was still on, and that window
// then woke nothing).
// (…whether this realm is the main one asked once: a realm's number is its own for good — the main realm's global
// asked each time, which a new page's context replaces under the windows it opened)
let mainRealm = null;
const flagHolder = function () {
  const NS = hostNamespace;
  if (!NS) return globalThis;
  mainRealm ??= NS.contextOf(globalThis) === 0;
  return mainRealm ? globalThis : NS.contextGlobal(0);
};
realmHooks.timersActive = false;
// The window's clock — the main realm's — is followed by its workers (`Browser#run_worker`), which the host tells of it as
// a step leaves it. Once the tab has a worker to follow it, every move of the clock is told to the host too, through the
// main realm's `windowClockAt` (timers.rs `move_clock`). Set from any realm of the tab, as it makes its first
// worker, service worker or remote port. (A worker's own realm follows nothing: its workers are the window's to follow
// too.)
export const followWindowClock = function () {
  if (realmHooks.isWorker !== true) dom.clockFollow(hooksOf(flagHolder()).hostObject.windowClockAt);
};
// A task of the tab's asked a worker something it answers on its own event loop — a fetch its service worker handles —
// which the window's step ends at (`runLoopStepBody`), for the host to run the worker up to that time before the window
// goes on (V8Runtime#run_loop_step, worker_records.rs `asked`): the event dispatched at the time it was asked,
// whatever the worker's thread made of the race, and a timer its answer waits on due on the window's clock from then.
// (…none on a page that never had a worker to follow it: `followWindowClock` — a BroadcastChannel among its frames alone
// ends no step)
export const askedWorker = function () {
  if (realmHooks.isWorker === true) return;
  if (dom.clockFollowed()) hooksOf(flagHolder()).workerAsked = true;
};
const takeAsked = function () {
  const holder = hooksOf(flagHolder());
  if (holder.workerAsked !== true) return false;
  holder.workerAsked = false;
  return true;
};
// (…and by the host, for a page whose workers outlived the page before it: a service worker it may talk to without a
// ServiceWorker of its own — over a BroadcastChannel)
hostSteps.followWindowClock = followWindowClock;
// (…the host told, where it still hears this realm: a disposed frame's window, whose functions a page kept — its
// `requestAnimationFrame`, its `setTimeout` — has no host to tell, and those take nothing: timers.rs `takes_timers`)
const setTimersActive = function (flag) {
  try { hostObject.setTimersActive(flag); } catch (_) { return; }
  hooksOf(flagHolder()).timersActive = flag;
};
const timersActiveNow = function () { return hooksOf(flagHolder()).timersActive === true; };
// The one sanctioned way for ANOTHER module's pending-work source (observers.js's
// pending intersections) to make the driver keep stepping: the same
// idle→active transition a newly scheduled timer makes. Exported so the flag
// access stays on this cached path rather than growing second, differently
// guarded `globalThis` loads elsewhere.
export function wakeLoop() { if (!timersActiveNow()) setTimersActive(true); }
// …and one owed a rendering update of its own — the focus fixup's (dom-nodes.js `STEP_FOCUS_FIXUP`): the loop kept
// stepping until a frame has run, whatever else a step leaves pending.
let frameOwed = false;
export function oweFrame() {
  frameOwed = true;
  wakeLoop();
}

// The timers, and the tasks the platform queues on their list, are the engine's (timers.rs): what each runs, when it
// falls due and the period it repeats at, in the order they run — and the virtual clock they fall due on (`clockNow`),
// the event loop's, which its steps move (timers.rs `move_clock`): the agent's, one for every window realm of it. (None before the
// engine is: a snapshot's build.)
export const virtualNow = () => (dom ? dom.clockNow() : 0);

// The realm of a timer's callback — a string handler's, evaluated here, this one's.
function callbackRealm(handler) {
  if (!isCallable(handler)) return realmHooks.realmId();
  try { return hostNamespace.contextOf(handler); } catch (_) { return realmHooks.realmId(); }
}

// Event-loop state. The requestAnimationFrame callbacks are the engine's (timers.rs `frames`), run in the render phase
// of `runLoopStep`. The active-flag (`setTimersActive`) is a host fn, so it's only toggled on the idle⇄active
// transition of the whole pending set — `pendingEmpty` keeps that host call off the per-schedule path.
// Pending IntersectionObserver observations are runnable work exactly like a
// queued rAF: they run in the render phase of the next step, so they must keep
// the pending-set non-empty or the driver would stop stepping before delivery.
// …and so is an animation the style engine runs that needs frames: one waiting on one to start (its `ready`), or
// running to an end its events and its finished state fall at. Time passes for it as it would in a browser, though
// nothing else on the page waits: a transition a script started on an idle page never started, and its `ready`,
// `transitionend` and `finished` never came. (One with no end — a spinner — does not keep the page busy alone: frames
// for it would be rendered for as long as the page is open.)
// …and an autofocus candidate the next rendering update flushes (autofocus.js), on the realm's top-level document — the
// engine's to say, of this realm or, with `subtree`, of its frames too (timers.rs `realmPending`).
function pendingEmpty() {
  return !dom.realmPending(null, false);
}
function engineAnimationsDue() {
  return realmHooks.stylo === true && dom != null && dom.animNextFrameDelay() >= 0;
}
// What starts such an animation — a style flush, a Web Animations call — wakes the loop if it is idle: `wakeLoop` for
// the modules that cannot import this one (the style engine's bindings, which the animation modules this imports
// import in turn). So does a flush that left CSS images owed their fetch (rendered.rs `cssImagesWaiting`): a read's
// restyle of a page with nothing else to run, which the next rendering update fetches.
realmHooks.wakeForRendering = function () {
  if (!timersActiveNow() && (engineAnimationsDue() || dom?.cssImagesWaiting())) setTimersActive(true);
};
// A task the driver ran — a script, a user action — has ended, and what it changed in style is a style change a browser
// answers with a rendering update. An idle page has none coming, so the change is applied here, in this realm and its
// frames': which starts the transitions and animations it declares, and those keep the page stepping (above). A class
// change from `execute_script`, or in a frame a click on its parent restyled, started nothing until something else did.
// (A frame is applied whatever the flag says: an active window renders itself, not necessarily its frames before the
// next read. The window sets the flag when any of them is due now.)
hostSteps.settleIdleStyle = function (asFrame) {
  if (realmHooks.stylo !== true) return;
  if ((asFrame || !timersActiveNow()) && typeof realmHooks.updateStyle === 'function') realmHooks.updateStyle();
  if (dom.childFrames[0] !== 0) {
    for (let i = 0, list = dom.steppedRealms(); i < list.length; i++) {
      const id = list[i];
      try {
        const g = hostNamespace.contextGlobal(id);
        stepsOf(g)?.settleIdleStyle(true);
      } catch (_) {}
    }
  }
  if (!asFrame && !timersActiveNow() && subtreePending()) setTimersActive(true);
};
// Any pending work in this realm's SUBTREE (self + child realms, recursively)?
function subtreePending() {
  return dom.realmPending(null, true);
}
// Clear the PROCESS-WIDE "timers active" flag (`Driver#wait?`) — but only when
// nothing in the WHOLE realm tree (from the main realm down: its frames, the windows it opened, theirs) is pending. A FRAME
// realm's step sees only its own queue, and the callback it just ran may have
// queued work in the PARENT realm — a cross-realm postMessage delivery task — so
// a child-side "my queue is empty → flag off" stops the driver before that task
// ever runs (navigation-redirect-to-http: the helper frame's statechange-time
// `parent.postMessage` was stranded exactly this way). Any realm may still clear
// when the whole tree is idle, so an idle page's flag drops as eagerly as before.
// The tree walk runs only when a step/clear finds this realm's own queue empty —
// never on the hot non-empty path. (A worker's flag host fn is a no-op; a window the page opened in this isolate is
// its opener's to step — `steppedRealms` — though it is its own top: a popup idle while its opener has a timer due cleared
// the flag the opener's timer needed.)
function maybeClearTimersActive() {
  if (frameOwed || !pendingEmpty()) return;   // own queue non-empty (or a frame owed) ⇒ tree pending ⇒ nothing to clear
  if (hooksOf(flagHolder()).timersHeld === true) return;
  if (!dom.realmPending(0, true)) setTimersActive(false);
}
realmHooks.maybeClearTimersActive = maybeClearTimersActive;
// …the flag held as it is while a gesture of the keyboard runs the event loop between its tasks (form-fields.js `play`):
// each key's task queues the next turn's work, so it would toggle the host's flag twice a key — told once as it ends.
// (…told already, and held so: no idle→active transition to tell while a gesture holds it)
const activeHeld = () => {
  const hooks = hooksOf(flagHolder());
  return hooks.timersHeld === true && hooks.timersActive === true;
};
export function holdTimersActive(held) {
  const agent = flagHolder();
  hooksOf(agent).timersHeld = held;
  if (!held) hooksOf(agent).maybeClearTimersActive();
}
// One microtask checkpoint (HTML "perform a microtask checkpoint") — the native, in-isolate
// `RustyRacer.drainMicrotasks`, so it's ~sub-µs, not a cross-thread round-trip: it drains Promise
// continuations + the microtask-scheduled MutationObserver delivery (which itself rechecks
// IntersectionObservers) — then the steps HTML runs after the drain, "cleanup Indexed Database
// transactions" (`afterMicrotaskCheckpoint`). `yield` is it: the dispatch paths call it between
// listeners, each task of a loop step is followed by it and the step begins with it, and a script the
// host runs (`evalScript`) ends with it — the drain rusty performs after every host call does not
// run the steps.
// The steps are the agent's, as the checkpoint is — it drains every realm's microtasks — so every realm
// keeps them in one list, its main realm's: an iframe's IDBDatabase makes a transaction in a task of its
// parent, whose checkpoint is the one that ends it.
let checkpointSteps = null;
const agentSteps = () => (checkpointSteps ??= (hooksOf(agentGlobal()).checkpointSteps ??= newList()));
export function afterMicrotaskCheckpoint(step) { listPush(agentSteps(), step); }
function microcheck() {
  const NS = hostNamespace;
  if (!NS) return;   // (…none while the snapshot is made)
  NS.drainMicrotasks();
  // (…and the custom element reactions' backup element queue, where its microtask was lost with the realm that queued it)
  const ce = dom?.ceStack;
  if (ce !== undefined && ce[2] !== 0) {
    realmHooks.runBackupReactions();
    NS.drainMicrotasks();
  }
  const list = agentSteps();
  if (list.length === 0) return;
  // (…taken off by index: `splice` a page's to replace, as the iterator is)
  const taken = newList();
  for (let i = 0; i < list.length; i++) taken[i] = list[i];
  list.length = 0;
  for (let i = 0; i < taken.length; i++) taken[i]();
}
hostSteps.yield = microcheck;
// A host call that is a task of its own — an event the host delivers from off the event loop (a worker's message, a
// socket's frame), one per call — ending as a task does, with a checkpoint: the drain rusty performs after the call
// does not run the steps after it. Only an entry the host never reaches from inside running script: a checkpoint there
// would drain the script's microtasks before it finishes (the window's `load`, which a frame built under a parent's
// script fires, and `popstate`, which `history.back()` fires, are not ones). A service worker's streamed response
// frames are left plain too: wrapped, a page's cancel of the stream stopped reaching the worker
// (fetch-event-respond-with-readable-stream's cancel / abort subtests) — not yet understood. (A function declaration:
// an import cycle sees it before this module runs.)
export function hostTask(deliver) {
  return function (...args) {
    try { return reflectApply(deliver, undefined, args); } finally { microcheck(); }
  };
}

// The clock `Date` and `performance.now()` read: the realm's high resolution time (agent_clock.rs `hrNow`) — its virtual
// clock, which its event loop's steps move (timers.rs `move_clock`) and the host moves as real time passes between its polls, and
// beside it the real time the agent's scripts have run for, inside their turns, which no step moves (a script spinning
// until `Date.now()` has gone on by 50 ms sees it go on); held where another agent's message or a timer brought it on; a
// worker's on its window's clock. Read LIVE, so a read inside a timer callback sees the instant it fired at, and
// `Date.now()` and `performance.now()` agree with what `setTimeout` saw: Backburner (Ember's runloop) stores its deadlines
// as `Date.now() + wait` and checks them on each `setTimeout`-driven tick, and a `Date` on the wall clock alone never
// caught up with a virtual one. Not the wall clock beside the virtual one, which counted the time between the host's polls
// twice: a page at rest ran its `Date` at twice its timers' pace. (None before the engine is: a snapshot's build.)
export const hrNow = () => (dom ? dom.hrNow() : 0);
// A worker's time on its window's clock, and how long it has been on its own since (agent_clock.rs `WorkerClock`): what a
// service worker's answer took (sw-client.js).
export const windowTimeHere = () => dom.windowTimeHere();
export const spentSince = (base) => dom.spentSince(base);
// (…this realm a worker's, as its scope's install says: workers.js `installWorkerScope`)
export const markWorkerRealm = () => dom.clockWorkerRealm();
// The time origin, taken as the realm's document booted or its worker began, with the host's offset (`travel`) — `shift`,
// a worker's: how far the agent's `Date` scale stood ahead of its maker's `Date` — else as it is first read: agent_clock.rs
// `clockEpochSet`. (…and the offset it holds, what a worker this realm makes takes, and a window's document's as it loads:
// `timeTravel`, `timeTravelSet`; a frame's its parent's as it is made: `timeTravelFrom`)
hostSteps.setClockEpoch = (ms, since = 0, shift = 0, travel = 0) => dom.clockEpochSet(ms, since, shift, travel);
hostSteps.timeTravel = () => dom.timeTravel();
hostSteps.setTimeTravel = (ms) => dom.timeTravelSet(ms);
hostSteps.timeTravelFrom = (realm) => dom.timeTravelFrom(realm);
const _origDateNow = Date.now;
export const timeOriginNow = () => (dom ? dom.timeOrigin() : _origDateNow());
// …and the time now on it, in milliseconds since the epoch, before the host's offset: a worker's time origin as this realm
// makes it (workers.js).
export const clockNow = () => dom.realmTime();
// How far the agent's `Date` scale stands ahead of this realm's `Date` (agent_clock.rs `agentShift`), and the time a
// message this realm posts carries, which it lands no earlier than (workers.js `encodeMessage`): on that scale.
export const agentShift = () => dom.agentShift();
hostSteps.agentShift = agentShift;
export const windowTimeNow = () => dom.wireNow();
// …and on to `ms` at least, where it stands before it, HELD there until its own time passes it (agent_clock.rs
// `clockAtLeast`).
export function clockAtLeast(ms) {
  dom.clockAtLeast(ms);
}
// (…the driver's own read of it — an event's timeStamp's, a File's lastModified — which no page's replacement of
// `Date.now` (a fake-timer library's) reaches: a time value, an integer, as ECMA-262's `Date.now()` is)
export const platformDateNow = function now() { return dom ? dom.dateNow() : _origDateNow(); };
// (…`Date.now` itself bound, as the constructor below is: a native function's source to `Function.prototype.toString`)
const dateNow = platformDateNow.bind(null);
Object.defineProperty(dateNow, 'name', { __proto__: null, value: 'now' });
Date.now = dateNow;
// The `Date` constructor of the same clock — the native one reads the wall clock, which this one does not follow. A Date
// as ECMA-262 has it, of the virtual clock: called as a function, the string of now; constructed with no argument, now —
// one value, the common case, made as the native constructor makes it, no array between — and its `name`, `length`,
// statics, prototype and `prototype.constructor` a native Date's. Bound, so `Function.prototype.toString` reads it as
// the native function it stands for, which feature detection asks (a Proxy of the native constructor reads so too, at
// two and a half times the cost of a `new Date(x)`).
const _OrigDate = globalThis.Date;
{
  // (…each arity the native constructor's own call, where nothing subclasses it: a `new Date(y, m, d)` — moment's — as
  // cheap as a native one, no array between)
  const make = function (a, b, c, d, e, f, g) {
    if (new.target === undefined) return new _OrigDate(platformDateNow()).toString();
    if (new.target !== make) return reflectConstruct(_OrigDate, arguments.length === 0 ? [platformDateNow()] : arguments, new.target);
    switch (arguments.length) {
      case 0: return new _OrigDate(platformDateNow());
      case 1: return new _OrigDate(a);
      case 2: return new _OrigDate(a, b);
      case 3: return new _OrigDate(a, b, c);
      case 4: return new _OrigDate(a, b, c, d);
      case 5: return new _OrigDate(a, b, c, d, e);
      case 6: return new _OrigDate(a, b, c, d, e, f);
      default: return new _OrigDate(a, b, c, d, e, f, g);
    }
  };
  make.prototype = _OrigDate.prototype;
  const Date = make.bind(null);
  Object.defineProperty(Date, 'name', { __proto__: null, value: 'Date' });
  Object.defineProperty(Date, 'length', { __proto__: null, value: 7 });
  Object.defineProperty(Date, 'prototype', { __proto__: null, value: _OrigDate.prototype, writable: false });
  Object.defineProperty(_OrigDate.prototype, 'constructor', { __proto__: null, value: Date, writable: true, configurable: true });
  for (const name of ['now', 'parse', 'UTC']) {
    Object.defineProperty(Date, name, { __proto__: null, value: name === 'now' ? dateNow : _OrigDate[name], writable: true, configurable: true });
  }
  globalThis.Date = Date;
}

// HTML timer "timeout" is a WebIDL `long` (int32): ToInt32 the argument, then
// "if timeout is less than 0, set timeout to 0". So `setTimeout(f, 2**32)` wraps
// to 0 and fires promptly (matching browsers), and a negative delay becomes 0.
// `ms | 0` is exactly ToInt32 (NaN/undefined → 0, 2**32 → 0, 2**31 → -2**31).
function toTimerDelay(ms) {
  const n = ms | 0;
  return n < 0 ? 0 : n;
}

// A timer of `delay` ms of the virtual clock, repeating where `repeats` — nested in the timer task running and clamped
// by its nesting level, and run no earlier on its realm's clock than its timeout after it was set: the engine's
// (timers.rs `timerAdd`: HTML timer initialization steps 5-7).
// A string handler of a timer an initiating script set: its text, compiled as the classic script named `name` whose record
// carries the referring script `referring` (engine.js `runScript`).
const stringHandler = (text, name, referring) => ({ __proto__: null, text, name, referring });
function scheduleTimer(handler, delay, args, repeats) {
  // `TimerHandler` is `(Function or DOMString)`: a non-callable handler is
  // coerced to a string NOW — so a `toString` side effect (the WebIDL "evil"
  // example) runs at call time — and eval'd at global scope when it fires. This
  // also means a non-function handler still returns a valid (non-zero) id.
  // (…a string the classic script it is compiled as when it fires — HTML timer initialization steps — of the initiating
  // script's base URL and fetch options: the active script's, by its name and the referring script its record carries
  // (module_map.rs `activeScript`); none on the stack, the realm's API base URL and the default fetch options)
  let h = handler;
  if (!isCallable(handler)) {
    const text = String(handler), active = dom.activeScript();
    h = active === null ? stringHandler(text, '', 0) : stringHandler(text, active[0], active[1]);
  }
  const wasIdle = pendingEmpty();
  const id = dom.timerAdd(h, args ?? null, delay, repeats, false, false);
  if (wasIdle && !activeHeld()) setTimersActive(true);
  return id;
}

// WindowOrWorkerGlobalScope's timers (the Window's bindings, window.js, and a worker's scope): `handler` and `timeout`
// converted, `args` the rest. One list of timers, so clearTimeout clears an interval too (HTML: one map of active
// timers).
export function setTimeout(handler, timeout, args) { return scheduleTimer(handler, toTimerDelay(timeout), args, false); }
export function setInterval(handler, timeout, args) { return scheduleTimer(handler, toTimerDelay(timeout), args, true); }
// (…a page's id, positive: no page clears a task of the platform's)
export function clearTimer(id) {
  if (id > 0 && dom.timerClear(id)) maybeClearTimersActive();
}
// A task the PLATFORM queues — a timeout signal's, an observer's notification, a network delivery — on the same list as
// the page's timers, so it runs in their order, but under a key that is no page timer's id (a negative one): a page
// clearing every id it can count to (teardown code does) clears none of the platform's work, and none of the ids it is
// given skips a number. The key cancels it (`cancelTask`). (…`ahead`: ahead of those due with it, timers.rs `AHEAD`)
// (…a task of a timeout — an XHR's `timeout`, an AbortSignal's — counted as a timer's is, and no earlier on its clock than
// that either: timers.rs `timerAdd`)
export function queueTask(handler, delay = 0, ahead = false) {
  return addTask(handler, delay > 0 ? delay : 0, ahead);
}
// (…`source` one the engine treats apart: TURN a crossing queue's turn — `runCrossings` — NETWORK a request's,
// `queueNetworkTask`, RESPONSE what goes on once a response is in, a navigation's or a script's; timers.rs `Source`)
const TURN = 1, NETWORK = 2, RESPONSE = 3, SPECULATIVE = 4, LOAD = 5;
function addTask(handler, delay, ahead, source = 0) {
  const wasIdle = pendingEmpty();
  const key = dom.timerAdd(handler, null, delay, false, true, ahead, source);
  if (wasIdle && !activeHeld()) setTimersActive(true);
  return key;
}
// (…a task's key, negative — of whichever realm queued it, which a task cancelled from another realm's code is: a toggle
// task a frame's prototype cancels)
export function cancelTask(key) {
  if (key < 0 && dom.timerClear(key)) maybeClearTimersActive();
}
// …and the driver's own tasks and microtasks, which a page's replaced `setTimeout` (a fake-timer library's) never
// reaches: hooks, as the modules that queue them are in import cycles with this one's.
// (…none once the realm is neutered, its document discarded — another realm's code asks it, by its hooks: dom-nodes.js)
let neutered = false;
realmHooks.neuterTasks = () => {
  neutered = true;
};
realmHooks.setTimeout = (handler, timeout) => (neutered ? 0 : queueTask(handler, toTimerDelay(timeout)));
// (…the engine's too, queued as a task: a WebAssembly compile's resolution — wasm.rs — an element's toggle event, a
// dialog's `close` — toggle_tasks.rs, dialogs.rs)
hostSteps.setTimeout = realmHooks.setTimeout;
// …and a request's (xhr.js), on the networking task source: what a frame's own script removing the frame still lets run
// to the end of the step (timers.rs `keep_network_tasks`), where its other tasks go.
realmHooks.queueNetworkTask = (handler, timeout) => addTask(handler, toTimerDelay(timeout), false, NETWORK);
// …and the task of this document's load, which a frame's load let go: in the place kept as that load began to fire,
// where one was (timers.rs `EventLoop::load_place`).
realmHooks.queueLoadTask = (handler) => (neutered ? 0 : addTask(handler, 0, false, LOAD));
realmHooks.clearTimeout = cancelTask;
// (…and a task of the engine's cancelled, its key the one `setTimeout` gave: a toggle task a newer change replaces —
// toggle_tasks.rs)
hostSteps.clearTimeout = cancelTask;
// …and what a frame's navigation goes on with past the steps HTML "navigate" runs at once, behind whatever else is due
// (timers.rs `BEHIND`).
realmHooks.queueNavigationTask = (handler, timeout) => addTask(handler, toTimerDelay(timeout), false, RESPONSE);
// …and a BroadcastChannel's delivery (broadcast-channel.js `bcTask`), behind what is due with it alike: HTML leaves the
// choice among task sources to the event loop, and Chrome's and Firefox's run a zero timer set after the post ahead of
// its deliveries — this realm's own channel's too — and a 4 ms one after them (measured 2026-12-08, Chrome 157 / Firefox
// 159, csim-bench win15 `scen_mail`), a post reaching its channels by way of another thread.
realmHooks.queueMessageTask = (handler) => addTask(handler, 0, false, RESPONSE);
// …and what a script's fetch goes on with, its response in, behind what is due with it alike — `delay` after now, where
// its server took that long (script_fetch.rs) — in turn as of its parse's beginning, a fetch the parser began as it
// scanned ahead (`speculative`: timers.rs `SPECULATIVE`).
export const queueResponseTask = (handler, delay = 0, speculative = false) =>
  (neutered ? 0 : addTask(handler, delay, false, speculative ? SPECULATIVE : RESPONSE));
// …and the same of a navigation the host makes — a frame's `location`, a link or a form targeting one, its reload: planned
// by the bindings at once, which the host takes as the event loop's navigation turn has run (frame_navigation.rs
// `Plans::through`), its step over there for the host to go on with, off this stack. One turn at a time, of the agent's,
// in its main realm, whatever frame's realm a plan's document goes with; none where one is queued.
const navigationTurn = () => dom.navigationTurnRan();
export function queueNavigationTurn() {
  const agent = flagHolder();
  if (agent !== globalThis) return stepsOf(agent).queueNavigationTurn();
  if (dom.navigationTurnQueued()) return;
  dom.navigationTurnKey(addTask(navigationTurn, dom.navigationTurnDelay(), false, RESPONSE));
  // (…the host told, so a drain with none queued asks nothing: browser.rb `run_navigation_turn`)
  hostObject.navigationTurnQueued();
}
hostSteps.queueNavigationTurn = queueNavigationTurn;
// (…asked by the host, as a frame it is to enter may have one under way: browser.rb `switch_to_frame`)
hostSteps.navigationTurnQueued = () => dom.navigationTurnQueued();

// `requestAnimationFrame` — real browsers fire callbacks in the rendering steps
// of the event loop, after the current task + its microtask checkpoint. The engine
// keeps them (timers.rs `frames`) and the render phase of `runLoopStep` runs them
// (with a microtask checkpoint after each, per spec). Because Ruby drives one
// `runLoopStep` per Capybara poll = one virtual frame, Turbo's
// `await new Promise(r => requestAnimationFrame(r))` still resolves within the
// step the click triggered (the feedback_raf_as_microtask invariant), now via an
// ordered render phase rather than the microtask hack. A pending rAF keeps the
// active flag set so polling continues until the render phase runs.
export function requestAnimationFrame(cb) {
  const wasIdle = pendingEmpty();
  const id = dom.frameAdd(cb);
  if (wasIdle && !activeHeld()) setTimersActive(true);
  return id;
}
export function cancelAnimationFrame(id) {
  dom.frameCancel(id);
}
// queueMicrotask — spec says "queue a microtask": schedule the callback on the
// agent's microtask queue, which runs at the next checkpoint before the next
// macrotask. We route it onto V8's own job queue, which `microcheck()` (the
// native `RustyRacer.drainMicrotasks` checkpoint, run on every `runLoopStep`
// task + render phase, and implicitly at every eval boundary under V8's kAuto
// policy) drains to exhaustion — so a `queueMicrotask -> DOM -> queueMicrotask`
// chain fully settles within the step that triggered it. settle stays live
// across such chains because `settleGen` bumps synchronously in-isolate on each
// DOM/URL mutation regardless of which job queue is running, so it does NOT
// need this to register as a pending macrotask.
// (…`cb` a VoidFunction its binding converted: a non-callable one a TypeError there, not a string handler)
export function queueMicrotask(cb) {
  // Two subtleties in the routing:
  //   - `() => cb()` (not `.then(cb)`): a VoidFunction takes no arguments, so
  //     the Promise's resolution value must not leak through as cb's first arg —
  //     queued by the intrinsics (`platformMicrotask`), whatever a page made of `Promise`.
  //   - try/reportError: per HTML "report the exception", a throwing microtask
  //     surfaces through `reportError` (a global `error` event), NOT an unhandled
  //     promise rejection. Letting the throw reject this Promise would mis-route
  //     it through the PromiseRejectionEvent channel and fire apps'
  //     `unhandledrejection` listeners (Sentry et al.) where a real browser
  //     fires an `error` event instead.
  platformMicrotask(() => {
    try { cb(); } catch (e) { realmHooks.reportCallbackError(cb, e); }
  });
}
realmHooks.queueMicrotask = queueMicrotask;
// (…and the engine's: the stable state "update the image data" awaits — image_requests.rs)
hostSteps.queueMicrotask = queueMicrotask;

hostSteps.virtualNow = virtualNow;
// Whether the event loop has work to run now (timers.rs `agentReady`) — the Worker run-loop gates its drain on this (workers
// no-op hostObject.setTimersActive).
hostSteps.hasReadyTimer = () => dom.agentReady();

// The time, on the virtual clock, to the next work this realm's event loop has due — a requested animation frame 0, its
// earliest timer, a frame an animation the style engine runs is due — and its frames', whose tasks its steps run, or -1
// for none: the engine's (timers.rs `nextTimerDelay`). The Ruby horizon gate
// (tick_real_time) uses it to decide whether the next timer is close enough to fast-forward to, vs a far-future
// session / analytics timer to leave parked.
hostSteps.nextTimerDelay = () => dom.nextTimerDelay();

// The rendering update — run ONCE per rendering opportunity of the event loop's (`runLoopStep`), after the tasks due
// before it. Mirrors the HTML "update the rendering" steps we can model, for every document of the event loop (`docs`, in
// tree order — each after its container's document, those of one document in the tree order of their containers: the
// engine's `agentRealms`), each step for all of them before the next: rAF callbacks (each followed by a microtask
// checkpoint, the spec ordering invariant) — the page's, then its frames', then theirs, where each frame had run its own
// a step behind its parent's — then an IntersectionObserver recheck, then any still-queued MutationObserver delivery,
// then a final checkpoint. (Per-task `microcheck()` already drains the microtask-scheduled MO delivery + its IO recheck
// mid-step; these are the once-per-frame backstop.)
// The document's "pending scroll event targets" (CSSOM-View): `scroll` first, then `scrollend`,
// each coalesced to one per scroller. Also kicked from a microtask when a scroll happens on a page
// with nothing else pending — see `scheduleScrollFlush` in dom-nodes.js.
function flushScrollEvents() {
  if (typeof realmHooks.flushScroll    === 'function') realmHooks.flushScroll();
  if (typeof realmHooks.flushScrollEnd === 'function') realmHooks.flushScrollEnd();
}

// (Defined from the start: the rendering update reads them every frame, and a global it never finds is a property miss.)
if (realmHooks.updateStyle === undefined) realmHooks.updateStyle = null;
if (hostSteps.resizeSteps === undefined) hostSteps.resizeSteps = null;
if (realmHooks.flushAutofocus === undefined) realmHooks.flushAutofocus = null;
if (realmHooks.animationSignals === undefined) realmHooks.animationSignals = null;

// This realm's document's part of each step of the rendering update, in order (`runRenderPhase`).
const renderSteps = [
  // "Flush autofocus candidates" of a top-level document comes before the resize steps (dom-nodes.js). (…the update
  // begun for the style engine first: what the steps before its animations' update make is the update's own, timers.rs
  // `in_update`)
  function () {
    if (realmHooks.stylo === true) dom.styleUpdateBegins(true);
    if (typeof realmHooks.flushAutofocus === 'function') realmHooks.flushAutofocus();
  },
  // "Run the resize steps" comes first of the rest: a window that changed size fires `resize`, and a frame whose
  // container changed size gets its new viewport.
  function () { if (typeof hostSteps.resizeSteps === 'function') hostSteps.resizeSteps(); },
  // "Run the scroll steps" comes next in the HTML rendering update — before this frame's animation callbacks and before
  // the intersection observations (Chrome, measured on a page that scrolls with an rAF pending: `scroll`, `scrollend`,
  // then the rAFs, then the IO callback). Running them after rAF instead handed a sticky header or a virtual scroller the
  // frame's animation callback before the scroll event that frame was about.
  flushScrollEvents,
  // An animated element's box follows its animation: the clock has moved since the last update, so whatever reported an
  // interpolated value then needs its layout again now.
  flushAnimationFrame,
  // (…the callbacks requested so far, taken as the frame begins — one these request runs in the next — each as its turn
  // comes, one an earlier cancelled passed by — each passed the frame's time on the document's timeline, its time origin's
  // as `performance.now()`'s is: HTML "run the animation frame callbacks" with the update's `now`, a frame's made 2 s
  // into the page's read 2,000 ms ahead of its own clock on the event loop's)
  function () {
    if (dom.frameBegin() === 0) return;
    const now = animationNow();
    try {
      for (let cb; (cb = dom.frameNext()) !== undefined;) {
        try { cb(now); } catch (e) { logThrew('requestAnimationFrame cb', e); }
        microcheck();
      }
    } finally {
      dom.frameEnd();
    }
  },
  function () {
    // The rendering update's style update, after the animation frame callbacks (HTML "update the rendering"): what they
    // changed starts its transitions and animations in this frame, and their events are the next frame's to send.
    if (typeof realmHooks.updateStyle === 'function') realmHooks.updateStyle();
    // …and the animations made since this update moved the timeline — by its animation frame callbacks, or the style it
    // updated — started with it: their pending tasks run at its time, as a browser commits them with the frame it renders
    // (WPT web-animations start-time-compat: an animation started in an animation frame callback starts at that frame's
    // timeline time, which Chrome, Firefox and Safari agree on — webkit.org/b/290993). Their start times alone: the
    // events they owe are the next update's "update animations and send events" to generate and sort with the rest (Web
    // Animations §4.2), not this one's (animations.rs `commit_pending`).
    if (realmHooks.stylo === true && dom.animNextFrameDelay() === 0) {
      dom.styleCommitPending();
      if (typeof realmHooks.animationSignals === 'function') realmHooks.animationSignals();
    }
    // …and the CSS-embedded image resources the content it styled needs (background / cursor / list-style / content
    // url()s), which a browser fetches at the rendering update: the ones the restyles since the last left owed (none on a
    // settled page).
    if (typeof realmHooks.flushCssResources === 'function') realmHooks.flushCssResources();
  },
  // …the resize observations' loop on the layout it gives, then the intersection observations, on the layout THEIR
  // callbacks left.
  updateResizeObservations,
  // …the focus fixup: a focused element no longer focusable — hidden, display:none, inert, disabled — loses focus
  // (focus_update.rs `focus_fixup`), before the intersection observations, which see the layout its listeners leave.
  function () {
    frameOwed = false;
    dom.focusFixup();
  },
  // …the lazy load intersection observer's, then the page's: an image lazy loading put off fetched where it intersects
  // the viewport now (dom-nodes.js, image_requests.rs `imageLazyResume`).
  function () {
    if (typeof realmHooks.resumeLazyImages === 'function') realmHooks.resumeLazyImages();
    updateIntersectionObservations();
  },
  // …and again for anything the rAFs and the observations scrolled, so it does not wait a frame.
  flushScrollEvents,
  function () { if (hasObservers() && hasQueuedRecords()) deliverMutations(); }
];
// (…each step of it run here for this realm's document by the event loop's rendering update, run in its main realm — and,
// as the update ends, a task boundary: the legacy `window.event` an event-loop-driven dispatch may have left set for its
// continuations cleared (see runTask / maybeFireFrameLoad), so it doesn't leak past the frame into a later task or a
// Ruby-side evaluate_script)
realmHooks.renderStep = (step) => renderSteps[step]();
realmHooks.renderEnd = () => {
  realmHooks.currentEvent = undefined;
  if (realmHooks.stylo === true) dom.styleUpdateBegins(false);
};

function runRenderPhase() {
  dom.renderBegins();
  // Microtask checkpoint precedes the rendering steps: a pending microtask may
  // be what SCHEDULES an rAF (Turbo's `await new Promise(r => rAF(r))` — the
  // Promise.then runs here and queues the rAF), so drain microtasks before the
  // rAF queue, not after.
  microcheck();
  if (dom.childFrames[0] === 0) {
    for (let i = 0; i < renderSteps.length; i++) { const step = renderSteps[i]; step(); }
    microcheck();
    realmHooks.renderEnd();
    return;
  }
  const docs = eventLoopGlobals(dom.agentRealms());
  for (let step = 0; step < renderSteps.length; step++) {
    for (let i = 0; i < docs.length; i++) {
      const g = docs[i];
      try { hooksOf(g).renderStep(step); } catch (e) { logThrew('rendering update', e); }
    }
  }
  microcheck();
  for (let i = 0; i < docs.length; i++) {
    const g = docs[i];
    try { hooksOf(g).renderEnd(); } catch (_) {}
  }
}
// The globals of realms `ids`, those still there — this one's its own.
function eventLoopGlobals(ids) {
  const found = newList();
  for (let i = 0; i < ids.length; i++) {
    const id = ids[i];
    const g = id === 0 ? globalThis : realmGlobal(id);
    if (g) found[found.length] = g;
  }
  return builtList(found);
}
function realmGlobal(id) {
  try {
    const g = hostNamespace.contextGlobal(id);
    return g && hooksOf(g) !== undefined ? g : null;
  } catch (_) {
    return null;
  }
}

// One run of the event loop's task→microtask-checkpoint→render sequence, bounded
// by `maxMs` of virtual time and `maxIter` tasks. ONE host call: pick/run/
// checkpoint/render all happen JS-side (no per-task Ruby boundary). Returns
// `{ fired, gen, dirtied, raf }` — `fired` = tasks run (the find-cache-invalidation
// count that `drainTimers` callers want), `gen` = the settleGen after the step
// (Ruby dirties the find cache on a gen delta), `dirtied` = gen changed this step,
// `raf` = an animation frame is still queued AFTER the render phase (a continuing
// rAF chain — lets a frame-cadence caller tell "more frames to render" from idle
// even when the rAF mutated nothing). When `yieldOnGen`, returns to Ruby the
// instant settleGen bumps (one observable boundary per poll — the settle
// gen-yield contract).
// The event loop's clock moved on by the host: to `to`, with no task run — the virtual time a worker's answer took while the window waited on
// it in place (Browser#await_worker_reply), which passed for the window too; on by `ms` — a script's that waited that
// long inside a sync XHR; and a worker's catching up with its window's clock, moved where it has nothing to run (`idle`):
// timers.rs `clockTo` / `clockBy`, agent_clock.rs `caughtUp`.
hostSteps.clockAtLeast = (to) => dom.clockTo(to);
hostSteps.clockMovedBy = (ms) => dom.clockBy(ms);
hostSteps.caughtUp = (ms, idle, date, held = 0) => dom.caughtUp(date, ms, held, idle);
// What another agent sent this realm — a message on any channel, a service worker's answer — `run` at the time it was sent
// at, `at` (its sender's clock as it sent it, on the agent's `Date` scale), among this realm's own work, in the realm's
// crossing queue, per `key` in the order they came (timers.rs `Crossings`): run now where the queue says so, else kept by
// its number until the queue gives it (`crossingRuns`, its index + 1, begun again as it empties), a turn of the queue's
// queued on the event loop where it says so (0), due with the task it waits behind.
let crossingRuns = newList(), crossingsKept = 0;
export function atItsTime(key, at, run) {
  const id = crossingRuns.length + 1;
  const next = dom.crossingAdd(key, at, id);
  if (next === id) {
    run();
    runCrossings(dom.crossingNext(false));
    return;
  }
  crossingRuns[crossingRuns.length] = run;
  crossingsKept++;
  runCrossings(next);
}
function runCrossings(next) {
  for (; next > 0; next = dom.crossingNext(false)) {
    const run = crossingRuns[next - 1];
    if (--crossingsKept === 0) crossingRuns = newList();
    else crossingRuns[next - 1] = undefined;
    run();
  }
  if (next === 0) addTask(crossingTurn, dom.crossingTurnDelay(), false, TURN);
}
const crossingTurn = () => runCrossings(dom.crossingNext(true));
// A host call a script waits inside — a synchronous request's, a server's or a worker's to answer — whose real time is the
// script's only as far as the virtual clock does not show it (agent_clock.rs `agentWait`): a server's sleep the host moved
// the clock by, a worker's answer, counted on both ran a parser-blocking script's clock at twice its fetch's time.
// (…`whole`, none of it at all: a wait on another agent, whose answer brings the model time it took — sw-client.js)
export function hostWait(call, whole = false) {
  dom.agentWait(true);
  try {
    return call();
  } finally {
    dom.agentWait(false, whole);
  }
}
// One step of the event loop, which the engine is told of: a step goes on with what is due in it in a realm whose context
// a task of its own disposed during it (a frame's script removing its own iframe), the engine's list going as it ends
// (timers.rs `agentStep`) — the globals of the realms whose tasks it ran kept for it, as their contexts may be gone by
// the time their next task comes up (`stepGlobals`).
let stepGlobals = null;
const runLoopStepLocal = function (maxMs, maxIter, yieldOnGen, mark = null, inTurn = false, until = null) {
  dom.agentStep(true);
  const outer = stepGlobals;
  stepGlobals = null;
  try {
    return runLoopStepBody(maxMs, maxIter, yieldOnGen, mark, inTurn, until);
  } finally {
    stepGlobals = outer;
    dom.agentStep(false);
  }
};
// A worker that closed itself (`self.close()`) runs no task after the one that closed it: they are discarded (HTML
// "close a worker" — its closing flag set, the event loop's queued tasks dropped).
let closed = false;
export const closeEventLoop = () => { closed = true; };
// What the engine's shared registries owe this realm for another realm's or a worker's call (engine-notices.js
// `deliver`), taken as each step begins — none until the realm first uses one.
let agentPoll = null;
export const setAgentPoll = (poll) => { agentPoll = poll; };
// requestIdleCallback §5.3-5.5: as a step has nothing due — its rendering update run — an idle period, its runnable
// callbacks run, each a task of its own, until its deadline (the engine's: timers.rs `idleBegin` / `idleNext`); idle.js
// invokes each with its IdleDeadline. One period a step: a callback requested by one waits for the next.
let idleInvoke = null;
export const setIdleInvoke = (invoke) => { idleInvoke = invoke; };
// …a callback requested — waking the loop as an animation frame's does, where nothing else was pending — or cancelled.
export function idleRequest(callback, timeout, timedOut) {
  const wasIdle = pendingEmpty();
  const handle = dom.idleAdd(callback, timeout, timedOut);
  if (wasIdle && !activeHeld()) setTimersActive(true);
  return handle;
}
export function idleCancel(handle) {
  dom.idleTake(handle);
  maybeClearTimersActive();
}
function runIdlePeriod() {
  if (idleInvoke === null || !dom.idleBegin()) return;
  for (let next; (next = dom.idleNext()) !== undefined;) {
    idleInvoke(next[1], false);
    microcheck();
    realmHooks.currentEvent = undefined;
  }
}
// This realm's part of each step of the event loop's, run by it in its main realm: as it begins, what the engine's shared
// registries owe it (`agentPoll`); as it has nothing due, its idle period (requestIdleCallback §5.3: "start an idle
// period" is the event loop's, for each Window of it); as it ends, the last object a brand check read let go of, as
// nothing of the step needs it now.
realmHooks.stepBegin = () => { if (agentPoll !== null && !closed) agentPoll(); };
realmHooks.idlePeriod = runIdlePeriod;
realmHooks.stepEnd = () => {
  forgetLastRecord();
  forgetLastAsked();
  forgetLastEventTarget();
};
// …each run for every realm of the event loop's, in tree order (`agentRealms`) — this one's alone, a page with no frame.
function eachRealm(hook) {
  if (dom.childFrames[0] === 0) return realmHooks[hook]();
  for (let i = 0, list = eventLoopGlobals(dom.agentRealms()); i < list.length; i++) {
    const g = list[i];
    try { hooksOf(g)[hook](); } catch (e) { logThrew(hook, e); }
  }
}
// The settle generation of the event loop's documents, whatever realm a task of it changed one of from: a frame's
// listener reaching into its parent, a parent's task into a frame (timers.rs `agentSettleGen`) — this realm's alone, a
// page with no frame.
const agentSettleGen = () => (dom.childFrames[0] === 0 ? currentSettleGen() : dom.agentSettleGen());

// One task of this realm's — its next, due by `limit`, the one the event loop's step picked (`agentNext`) — run, the
// clock moved to when it falls due, and its microtask checkpoint after it. Whether there was one.
const runTask = function (limit) {
  // The next timer due within the budget — the lowest due, and of those due at once the first scheduled — taken (one
  // that repeats, due again a period after it runs), the clock moved on to it: `[handler, args, page]`.
  const next = dom.timerNext(limit);
  if (next === undefined) return false;
  const handler = next[0], args = next[1], page = next[2];

  try {
    // (…a page's callback on the stack while it runs, whatever it is — a bound built-in's too: webidl.js
    // `scriptOnStack` — a platform task's none, the driver's own code)
    const running = page ? runningCallbacks() : null;
    if (running !== null) running.count++;
    // (…and its realm — the callback's, a string's this one's — the entry realm while it runs, on a page of several:
    // HTML "invoke a callback" prepares to run script in it — navigables.rs `entryRealm`)
    const entry = running !== null && dom.childFrames[0] !== 0
      ? dom.enterRealm(callbackRealm(handler))
      : null;
    // (…as a task of its own, outside whatever parse it runs beneath — a server's sleep in a style sheet's fetch the
    // parser's cascade made ticks the event loop: bridge.entry.js `realmHooks.leaveGraft`)
    const grafting = realmHooks.leaveGraft !== undefined && realmHooks.leaveGraft();
    try {
      if (isCallable(handler)) reflectApply(handler, null, args || pageList());
      else runScript(handler.name, handler.text, handler.referring);
    } finally {
      if (grafting) realmHooks.reenterGraft();
      if (running !== null) running.count--;
      if (entry !== null) dom.exitRealm(entry);
    }
  } catch (e) {
    // Per HTML "run the active timers", a throwing timer callback surfaces via
    // "report the exception" — a global `error` event (→ window.onerror), same
    // as queueMicrotask above — NOT a silently-swallowed log. The report fires
    // on the CALLBACK's realm (`frames[0].setTimeout(frames[1]-fn)` reports on
    // frame1), so route through `realmHooks.reportCallbackError`. A string handler
    // (eval'd in this realm) has no callback realm → reported locally.
    try { realmHooks.reportCallbackError(isCallable(handler) ? handler : null, e); } catch (_) {}
  }
  // (…the timer task over: its microtasks, each the running task of its own, nest in no timer — HTML "perform a
  // microtask checkpoint")
  dom.timerTaskEnd();
  microcheck();   // per-task microtask checkpoint (Promise continuations, MO delivery)
  // Per-task boundary: clear any `window.event` this task's event-loop-driven
  // dispatch left set for its (now-drained) continuations, so the NEXT task in
  // this step doesn't observe a stale current event (browsers clear per task).
  realmHooks.currentEvent = undefined;
  return true;
};
realmHooks.runTask = runTask;
// …and one of realm `realm`'s, of the event loop's — in that realm, whose module's state its run is (its clock's hold,
// its current event): this one's own, or another's through its global, the one the step began with where its context is
// disposed since.
// (…its global kept from its first task in the step on, by realm in an object of no prototype — a Map is filled by its
// constructor's walk of `Array.prototype[Symbol.iterator]` and read by `Map.prototype.get`, both a page's to replace —
// and its task run by its realm's hooks, which no global of the realm's names)
function runTaskIn(realm, limit) {
  if (realm === 0) return runTask(limit);
  let g = stepGlobals !== null ? stepGlobals[realm] : undefined;
  if (g === undefined) {
    g = realmGlobal(realm);
    if (!g) return false;
    (stepGlobals ??= { __proto__: null, 0: globalThis })[realm] = g;
  }
  try {
    return hooksOf(g).runTask(limit);
  } catch (e) {
    logThrew('task', e);
    return true;
  }
}

// (…`until`, a spin's: the step over once it says so — or, as any step is, at a worker's asking or the navigation turn,
// which the spin hands its caller: `hostSteps.spinUntil`)
const runLoopStepBody = function (maxMs, maxIter, yieldOnGen, mark = null, inTurn = false, until = null) {
  if (typeof maxMs   !== 'number') maxMs   = 2000;
  if (typeof maxIter !== 'number') maxIter = 10000;
  yieldOnGen = !!yieldOnGen;
  // The legacy `window.event` (current event) is cleared at each task boundary
  // below (after every per-task microtask checkpoint, and at the end of the
  // render phase): an event-loop-driven dispatch (e.g. frame `load`,
  // maybeFireFrameLoad) LEAVES it set so its same-checkpoint promise
  // continuations observe it (DOM "inner invoke": the checkpoint in "clean up
  // after running script" precedes the per-listener current-event restore), then
  // the boundary clear ensures the NEXT task / a later-resumed continuation sees
  // `undefined`, matching real browsers. A synchronous dispatch restores
  // `window.event` itself, so these clears are no-ops for the common case.
  const startNow = virtualNow();
  const limit    = startNow + maxMs;
  const startGen = currentSettleGen();
  const startAgentGen = agentSettleGen();
  let iter = 0, fired = 0;
  const result = (extra) => {
    const g = currentSettleGen();
    const r = { fired, gen: g, dirtied: g !== startGen || agentSettleGen() !== startAgentGen, raf: dom.agentFramesOwed(false) };
    if (extra) r.yielded = true;
    return r;
  };
  // (…a worker asked before the step began — by a script the host ran, a user action — the host's to have run already,
  // worker_records.rs `asked`: only this step's asking ends it, its first checkpoint's among it)
  const spin = mark !== null;
  if (!spin && until === null && flagHolder() === globalThis) realmHooks.workerAsked = false;
  microcheck();   // (…what ran since the last checkpoint — a script the host ran — cleaned up after first)
  eachRealm('stepBegin');

  while (!closed) {
    // (…a rendering update below counted against the step's cap, as a task is — and a step run for the tasks queued by a
    // mark over, as one at its cap is, once its next task is none of them: `runQueued`)
    if (iter++ >= maxIter || (mark !== null && !dom.timerNextQueuedBy(mark, inTurn)) || (until !== null && until())) return result();
    // HTML's event loop: a task, its microtask checkpoint, then a rendering opportunity — one this step takes before it
    // moves the clock on to a later task where a rendering update is owed (timers.rs `stepRenderOwed`).
    if (dom.stepRenderOwed(limit, realmHooks.stylo === true)) {
      runRenderPhase();
      continue;
    }
    // The task due first within the budget of every realm of the event loop's — HTML's event loop takes "the first
    // runnable task" of a task queue it chooses, and the task queues are the agent's, its frames' tasks among the page's:
    // the lowest due, and of those due at once the first queued, whichever realm queued it (timers.rs `agentNext`, which
    // moves the clock on to it) — run in its realm, or none → render phase. A frame's tasks ran in a batch after the page's whole step, up to a step
    // late, out of their order with the page's and with each other's.
    // (…a page of no frame, nor window, nor one whose task the step ran, its own: `runTask` takes none where none is due)
    const realm = dom.childFrames[0] === 0 && stepGlobals === null ? 0 : dom.agentNext(limit);
    if (realm < 0 || !runTaskIn(realm, limit)) {
      // (…none due within the budget: the step's rendering update, its last work — at most one a frame's interval, across
      // steps: timers.rs `stepRenderAt`. What it queued is the next step's to run — a lazy frame its intersection
      // observations started fetching answered after the read that follows, as a network's answer would be — the clock
      // pinned no later than the first of it: below.)
      if (dom.stepRenderAt(limit)) runRenderPhase();
      break;
    }
    fired++;
    // (…the step over at a task that asked a worker something, as the host runs that worker to now — no rendering update
    // of its own, which comes at its frame's time in the step that goes on. Not a run of a mark's tasks, which goes on to
    // their end.)
    if (!spin && flagHolder() === globalThis && realmHooks.workerAsked === true) {
      maybeClearTimersActive();
      return result(true);
    }
    // (…and at the navigation turn, for the host to take what it made due before anything else runs: `queueNavigationTurn`)
    if (dom.navigationTurnDue[0] !== 0 && !spin) {
      maybeClearTimersActive();
      return result(true);
    }
    if (yieldOnGen && agentSettleGen() !== startAgentGen) {
      // Run this frame's render phase BEFORE yielding — an rAF scheduled this
      // step is part of the current frame and must not be deferred past the
      // gen-bail (else `setTimeout(()=>'B',50); rAF(()=>'R')` would yield after a
      // sibling timer fires, putting 'B' before 'R' vs the real-browser 'R' first). (…none where one ran at this
      // instant already)
      if (!dom.stepRendered()) runRenderPhase();
      maybeClearTimersActive();   // last work drained by this task → clear flag (don't strand polling)
      return result();
    }
  }

  // …and one more frame at the moment an animation the style engine runs needs one, where that falls within the step
  // (timers.rs `stepAnimFrameAt`).
  if (realmHooks.stylo === true && dom != null && dom.stepAnimFrameAt(limit)) runRenderPhase();
  eachRealm('idlePeriod');
  // The clock pinned at `limit` even if idle, so a follow-up step reflects cumulative elapsed virtual time — but no later
  // than the work the step's last rendering update queued (timers.rs `stepPin`).
  dom.stepPin(limit, realmHooks.stylo === true);
  maybeClearTimersActive();
  return result();
};

// …and the tasks queued on the event loop by `mark` (timers.rs `task_mark`), run now — those a reload's history step
// waits on (browser.rb `run_queued_before_reload`) — as a step runs them: after the agents' notices (`runLoopStepLocal`),
// with no clock advance, as many at most as are left of them (`timersQueuedBy`), and only while the next task is one of
// them (`timerNextQueuedBy`): a task queued since that takes its turn ahead of them — a port's message one of them posted
// is none, being in turn — ends the run, the reload then waiting for the event loop's own steps. (…the agent's, run in
// its main realm, whichever realm's document reloads)
// (…`inTurn`: none `BEHIND` — what a parser waiting on a fetch runs, script.rs `parser_waits`)
hostSteps.runQueued = function (mark, inTurn = false) {
  const agent = flagHolder();
  if (agent !== globalThis) return stepsOf(agent).runQueued(mark, inTurn);
  return runLoopStepLocal(0, dom.timersQueuedBy(mark, inTurn), false, mark, inTurn);
};
// HTML "spin the event loop" until `done()` says what it waits for has come — the parser's wait on a deferred script's
// fetch (bridge.entry.js `awaitLanding`): the event loop's tasks run as a step runs them, every one due within `maxMs` of
// now — the clock moved on to them — those queued as it spins too, until `done()` (the agent's, run in its main realm).
// Whether it was cut short where a step is: a task asked a worker something, which the host runs to now
// (Browser#spin_serve_workers) before the spin goes on — `SPIN_ASKED` — or the navigation turn came, which the host takes
// once the spin is over — `SPIN_NAVIGATION` — else 0.
const SPIN_MAX_ITER = 10000;
export const SPIN_ASKED = 1, SPIN_NAVIGATION = 2;
hostSteps.spinUntil = function (done, maxMs) {
  const agent = flagHolder();
  if (agent !== globalThis) return stepsOf(agent).spinUntil(done, maxMs);
  realmHooks.workerAsked = false;
  runLoopStepLocal(maxMs, SPIN_MAX_ITER, false, null, false, done);
  if (realmHooks.workerAsked === true) {
    realmHooks.workerAsked = false;
    try { hostObject.spinServeWorkers(virtualNow()); } catch (_) {}
    return SPIN_ASKED;
  }
  return dom.navigationTurnDue[0] !== 0 ? SPIN_NAVIGATION : 0;
};
// …and the clock moved `ms` on, no task run: what the host leaves of a server's time to the instant its response comes in
// (Browser#server_slept_ms), the responses due then landing after the one it waited on.
hostSteps.clockOn = function (ms) {
  const agent = flagHolder();
  if (agent !== globalThis) return stepsOf(agent).clockOn(ms);
  dom.stepPin(virtualNow() + ms, realmHooks.stylo === true);
};
// A step of the event loop — the agent's, run in its main realm whichever realm's script asks for one (a frame's
// `drainTimers`). Its `maxIter` is the agent's budget: the tasks of every realm of it count against it, a frame's
// among the page's, where each realm's step had a budget of its own.
hostSteps.runLoopStep = function (maxMs, maxIter, yieldOnGen) {
  const agent = flagHolder();
  if (agent !== globalThis) return stepsOf(agent).runLoopStep(maxMs, maxIter, yieldOnGen);
  const r = runLoopStepLocal(maxMs, maxIter, yieldOnGen);
  // (…and the clock it left: the time a worker's own clock catches up to — Browser#run_worker — and whether a task of it
  // asked a worker something, which the host runs to that time first: `askedWorker`)
  // (…its `Date`'s own time, and where it is held, apart, on the agent's `Date` scale: what the time a worker reads runs on
  // from, and what it is held at with it — agent_clock.rs `stepDate`)
  r.now = virtualNow();
  const stepped = dom.stepDate();
  r.date = stepped[0];
  r.held = stepped[1];
  r.asked = takeAsked();
  r.navigation = dom.navigationTurnDue[0] !== 0;
  dom.navigationTurnDue[0] = 0;
  eachRealm('stepEnd');
  // (…and the agent's script turn over with the step: agent_clock.rs `agentIdle`)
  dom.agentIdle();
  return r;
};

// Back-compat alias: the wpt_runner harness + any fired-count caller drive
// `drainTimers` and want the number fired (never the gen-yield bail).
hostSteps.drainTimers = function (maxMs, maxIter) {
  return hostSteps.runLoopStep(
    typeof maxMs   === 'number' ? maxMs   : 2000,
    typeof maxIter === 'number' ? maxIter : 10000,
    false
  ).fired;
};
// Is there a pending requestAnimationFrame callback? The wpt_runner uses this as
// a "an animation-frame chain is still running" progress signal: unlike
// `pendingEmpty()`, it EXCLUDES the timer set (so it isn't held true by a
// far-future timer such as testharness's own 10 s timeout), so the runner can
// keep pumping render phases while an rAF-gated async test (e.g. focus-navigation
// `await waitForRender()` per hop) progresses, yet still bail to the force-timeout
// once the page idles. A self-rescheduling animation loop keeps this true and is
// bounded by the runner's frame cap.
realmHooks.hasPendingRAF = function () { return dom.frameCount() > 0; };

// Single clock-FREE probe of event-loop state, read once per `run_event_loop_frame`
// via a direct dom_call (NOT evaluate_script — so it never advances the virtual
// clock): a queued animation frame, a non-timer async channel in flight, and
// `nextTimer` = ms until the nearest scheduled timer (-1 = none). `nextTimer` lets
// a caller distinguish a page PARKED on a near-future `setTimeout` (e.g. a
// `step_timeout`-style 500 ms wait — a `scrollend` non-firing confirmation) from a
// genuinely idle one (only a far-future timer such as testharness's 10 s harness
// timeout left): without it the parked-timer case looks idle (no rAF, no async, no
// due-now work) and a caller would abandon the still-pending wait too early.
//
// Folds in CHILD realms: an iframe executor (the WPT dispatcher) polls on its OWN
// realm's timers, so a child-realm-only parked timer / rAF / async channel must keep
// the page non-idle — else the runner's idle-bail fires DURING a poll's randomDelay
// (≤100 ms, longer than a couple of frames) and force-timeouts a still-progressing
// multi-window test (the cross-partition.https flakiness). A child's raf and async are its own
// `realmHooks.eventLoopActivity`'s, which recurses, so grandchildren are covered; the next timer is the subtree's already,
// the engine's walk (`nextTimerDelay`).
realmHooks.eventLoopActivity = function () {
  let raf   = typeof realmHooks.hasPendingRAF === 'function'   ? !!realmHooks.hasPendingRAF()   : false;
  let async = typeof hostObject.asyncIoPending === 'function' ? !!hostObject.asyncIoPending() : false;
  {
    eachChildRealm(g => {
      const activity = hooksOf(g)?.eventLoopActivity;
      if (typeof activity !== 'function') return undefined;
      const c = activity();
      if (c.raf)   raf   = true;
      if (c.async) async = true;
      return undefined;   // visit every child (aggregate)
    });
  }
  return { raf, async };
};
hostSteps.eventLoopProbe = () => ({ ...realmHooks.eventLoopActivity(), nextTimer: hostSteps.nextTimerDelay() });
