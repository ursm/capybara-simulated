import { owesObservations, oweObservations } from './mutation-observer.js';
import { logThrew }                    from './console.js';
import { layoutGeneration } from './layout.js';
import { DOMRectReadOnly, readOnlyRectFrom } from './geometry.js';
import { PLATFORM, makeSlots, registerInterface, slotsOf, createObject, freeze, rootInterface } from './webidl.js';
import {
  convertIntersectionObserverArguments,
  installIntersectionObserver,
  defineIntersectionObserverEntry,
  defineResizeObserver,
  defineResizeObserverEntry,
  defineResizeObserverSize
} from './generated/bindings.js';
// Cycle with timers.js (it imports our update/pending fns) — safe: both edges
// are function declarations called only at runtime, never at module init.
import { wakeLoop }                    from './timers.js';
import { nidOf } from './node-identity.js';
import { builtList, dom, hooksOf, listMap, newList, realmGlobalOf, realmHooks } from './engine.js';
import { InternalMap, mathCeil, mathMin, numberIsNaN, objectFreeze, reflectApply } from './intrinsics.js';
import { BAD_ROOT_MARGIN, BAD_SCROLL_MARGIN } from './generated/engine/intersection.js';

// Observers: IntersectionObserver and ResizeObserver, which the rendering update runs against the layout engine (a
// PerformanceObserver is the performance timeline's: performance.js).

// ── IntersectionObserver ─────────────────────────────────────────────────────────────────────
// A real one, computed against the layout engine: the target's rendered box versus the root's
// (the viewport, or an element's box), expanded by `rootMargin` and clipped by any ancestor
// scroll container. It reports LEAVING as well as entering — the whole point of the API and the
// half a "fires true once" stub can never do (Discourse's header swaps the auth buttons for the
// topic title when the title scrolls OUT of view).
//
// Delivery follows the spec's shape but our clock: the update runs at the rendering update
// (timers.js), after a mutation batch, a scroll and a viewport change — each of those is a moment
// the geometry can have changed — and queues an entry for a target whose threshold index,
// intersecting or visible state moved; a task then notifies every observer with entries queued.
//
// The IntersectionObservers observing anything or holding entries — the engine's (intersection_observers.rs: their
// options, their targets' registrations, the update that measures them and queues their entries), each named by the
// number `ioCreate` gave it — and here, by that number, the objects whose callbacks a notify task calls: held for as
// long as the engine holds them (`ioHolds`).
const ioObservers = new InternalMap();

// "Parse a margin" (rootMargin / scrollMargin) — the engine's (intersection.rs `parse_margin`): its four sides as
// `[value, percent, …]`, or a SyntaxError; serialized back as each side's number and unit.
// What the engine's `ioOptions` refused, as the constructor's exception.
function optionsRefusal(code) {
  if (code === BAD_ROOT_MARGIN || code === BAD_SCROLL_MARGIN) {
    const name = code === BAD_ROOT_MARGIN ? 'rootMargin' : 'scrollMargin';
    return new SyntaxError(`Failed to construct 'IntersectionObserver': ${name} must be specified in pixels or percent.`);
  }
  return new RangeError("Failed to construct 'IntersectionObserver': Threshold values must be numbers between 0 and 1");
}

// IntersectionObserver delivery is FRAME-PACED, exactly as in a browser: every
// producer — `observe()`'s spec-mandated initial notification, a scroll, a DOM
// mutation — only RAISES the pending flag here, and the one site entries are
// queued at is the render phase's `updateIntersectionObservations` (once per
// `runLoopStep`), whose task notifies them.
// The flag participates in the event loop's pending-work contract
// (the engine reads it as it asks whether the realm has work: timers.rs `realmPending`; and raising it flips the
// driver's timers-active flag), so an otherwise idle page still gets a step and
// its entries — the reason the old model delivered on an eager microtask.
//
// The eager microtask was also a livelock: an app whose IO callback re-renders
// and re-observes its target (Discourse's composer-image-node) looped
// callback → mutate → observe → initial-callback unboundedly inside ONE
// microtask checkpoint, each round forcing a fresh layout pass — the ProseMirror
// composer spun thousands of passes inside a single `runLoopStep`. With
// entries queued once per step, that app loop advances one round per frame, which
// is what a browser's cadence imposes on it.
// (…the flag a word of the realm's the engine reads too — what keeps its event loop stepping, timers.rs `realmPending`
// (mutation-observer.js `owesObservations`) — this kind's and the resize observations')
const OBSERVATIONS_INTERSECTION = 1, OBSERVATIONS_RESIZE = 2;
const owed = owesObservations, owe = oweObservations;
function requestIntersectionUpdate() {
  if (ioObservers.size === 0 || owed(OBSERVATIONS_INTERSECTION)) return;
  owe(OBSERVATIONS_INTERSECTION, true);
  // The idle→active transition a newly scheduled timer makes: the driver's
  // settle/wait loops keep stepping while work is pending, and the render phase
  // of the next step is what delivers. ONE flag, raised only on the false→true
  // edge — a second "already woke the loop" latch drifted from this one and a
  // stuck latch silenced every later wake (review-caught: observe → disconnect →
  // clearTimeout left the page event-loop-dead).
  wakeLoop();
}

// Its slots: the callback, root, its options as the engine made them (intersection.rs `ioOptions`: the root margin
// parsed, both margins serialized, the thresholds a frozen list, ascending, the delay), trackVisibility, its number
// among the engine's (which keeps its targets' registrations), and the entries queued for the callback, which
// `takeRecords()` takes.
const ioOf = (o) => slotsOf(o, 'IntersectionObserver');
registerInterface('IntersectionObserver', (o) => ioOf(o) !== undefined);
export class IntersectionObserver extends Object {
  constructor(callback, options) {
    const converted = convertIntersectionObserverArguments(arguments);
    callback = converted[0];
    options = converted[1];
    // (…a margin a SyntaxError where it is not 1-4 pixel or percent lengths; a threshold a RangeError outside 0-1;
    // trackVisibility's delay at least 100 — the spec clamps it, where Chrome throws)
    const made = dom.ioOptions(
      options.rootMargin,
      options.scrollMargin,
      options.threshold,
      options.trackVisibility,
      options.delay
    );
    if (typeof made === 'number') throw optionsRefusal(made);
    const margins = made[0], rootMargin = made[1], scrollMargin = made[2], thresholds = made[3], delay = made[4];
    const self = createObject(new.target);
    const slots = makeSlots(self, 'IntersectionObserver');
    slots.callback = callback;
    slots.root = options.root;
    slots.rootNid = options.root === null ? -1 : nidOf(options.root);
    slots.margins = margins;
    slots.rootMargin = rootMargin;
    slots.scrollMargin = scrollMargin;
    slots.thresholds = freeze(thresholds);
    slots.delay = delay;
    slots.trackVisibility = options.trackVisibility;
    slots.id = dom.ioCreate();
    return self;
  }
}
rootInterface(IntersectionObserver);
installIntersectionObserver(IntersectionObserver, {
  observe(o, target) {
    const s = ioOf(o);
    if (!dom.ioObserve(s.id, nidOf(target), target, s.rootNid, s.margins, s.thresholds, s.trackVisibility, s.delay)) return;
    ioObservers.set(s.id, o);
    // (…the initial notification at the NEXT rendering update, never inside observe(): the pending flag raised is what
    // makes that update run)
    requestIntersectionUpdate();
  },
  unobserve(o, target) {
    const { id } = ioOf(o);
    if (!dom.ioUnobserve(id, nidOf(target))) ioObservers.delete(id);
    // (…the pending flag outliving the observers it was raised for would keep the driver stepping, and with nothing to
    // deliver no update pass would ever clear it)
    if (ioObservers.size === 0) owe(OBSERVATIONS_INTERSECTION, false);
  },
  disconnect(o) {
    const { id } = ioOf(o);
    if (!dom.ioDisconnect(id)) ioObservers.delete(id);
    if (ioObservers.size === 0) owe(OBSERVATIONS_INTERSECTION, false);
  },
  takeRecords(o) {
    const { id } = ioOf(o);
    const entries = takenEntries(id);
    if (!dom.ioHolds(id)) ioObservers.delete(id);
    return entries;
  }
});
globalThis.IntersectionObserver = IntersectionObserver;

// An entry: its slots the init's, its rects DOMRectReadOnly of the init's DOMRectInit.
const entryOf = (o) => slotsOf(o, 'IntersectionObserverEntry');
export const IntersectionObserverEntry = defineIntersectionObserverEntry({
  construct(slots, init) {
    slots.time = init.time;
    slots.rootBounds = init.rootBounds === null ? null : readOnlyRectFrom(init.rootBounds);
    slots.boundingClientRect = readOnlyRectFrom(init.boundingClientRect);
    slots.intersectionRect = readOnlyRectFrom(init.intersectionRect);
    slots.isIntersecting = init.isIntersecting;
    slots.isVisible = init.isVisible;
    slots.intersectionRatio = init.intersectionRatio;
    slots.target = init.target;
  }
});
globalThis.IntersectionObserverEntry = IntersectionObserverEntry;

// An observer's entries queued, taken (intersection_observers.rs `ioTakeRecords`): an IntersectionObserverEntry each.
function takenEntries(id) {
  const taken = dom.ioTakeRecords(id);
  if (taken === null) return builtList(newList());
  const targets = taken[0], z = taken[1];
  const rect = (k) => ({ x: z[k], y: z[k + 1], width: z[k + 2], height: z[k + 3] });
  return builtList(listMap(targets, (target, i) => {
    const k = i * 16;
    return new IntersectionObserverEntry({
      time: z[k],
      rootBounds: numberIsNaN(z[k + 1]) ? null : rect(k + 1),
      boundingClientRect: rect(k + 5),
      intersectionRect: rect(k + 9),
      isIntersecting: z[k + 13] === 1,
      isVisible: z[k + 14] === 1,
      intersectionRatio: z[k + 15],
      target
    });
  }));
}
// "Queue an intersection observer task": one at a time, to "notify intersection observers" — every observer with
// entries queued (`ioNotifyList`), its callback invoked with them, `this` the observer, an exception it throws reported.
// The entries of every observer are queued before any callback runs, so one's callback can take another's records.
let notifyQueued = false;
function queueNotifyTask() {
  if (notifyQueued) return;
  notifyQueued = true;
  realmHooks.setTimeout(notifyIntersectionObservers, 0);
}
function notifyIntersectionObservers() {
  notifyQueued = false;
  const notifyList = dom.ioNotifyList();
  for (let i = 0; i < notifyList.length; i++) {
    const id = notifyList[i];
    const o = ioObservers.get(id);
    const entries = takenEntries(id);
    if (!dom.ioHolds(id)) ioObservers.delete(id);
    if (!o || entries.length === 0) continue;
    const { callback } = ioOf(o);
    try { reflectApply(callback, o, [entries, o]); }
    catch (e) {
      try { realmHooks.reportCallbackError(callback, e); } catch (_) { logThrew('IntersectionObserver callback', e); }
    }
  }
}

// The spec's "update intersection observations" step, run from the RENDERING UPDATE — once per
// frame, not once per DOM mutation. That placement is both the spec's and the affordable one: each
// pass is real geometry now, and firing it from every mutation batch made an app-scale page
// unusable (a Discourse slice went from ~6 min to over 10 and tripped the script timeout) while
// amplifying the render → observe → render loop app headers have to latch against.
// A pass whose geometry generation hasn't moved has nothing to report, so it returns immediately.
let lastGeneration = null;
export function updateIntersectionObservations() {
  if (ioObservers.size === 0) { owe(OBSERVATIONS_INTERSECTION, false); return; }
  const gen = layoutGeneration();
  // The gen gate alone would swallow a fresh `observe()` on an unchanged page —
  // its initial notification is owed regardless of geometry movement — so the
  // pending flag bypasses it.
  if (gen === lastGeneration && !owed(OBSERVATIONS_INTERSECTION)) return;
  lastGeneration = gen;
  // Cleared BEFORE the callbacks: an observer re-observed (or a mutation made)
  // inside a callback raises the flag again and is delivered at the NEXT step's
  // render phase — one round of the callback → mutate → observe loop per frame.
  owe(OBSERVATIONS_INTERSECTION, false);
  // (…the engine's steps: intersection_observers.rs `ioUpdate`, which lays out the documents it measures in)
  const done = dom.ioUpdate(realmHooks.performanceNow());
  if (done[0]) queueNotifyTask();
  // (…a target its delay skipped is owed an update once the delay is over, whatever moves by then — owed THEN, by a
  // timer: owed now, the page would ask for a rendering update at every frame the delay lasts)
  if (done[1] >= 0) requestIntersectionUpdateIn(done[1]);
}
// …one timer at a time, the earliest asked for.
let delayedUpdateAt = Infinity;
function requestIntersectionUpdateIn(ms) {
  const at = realmHooks.performanceNow() + ms;
  if (at >= delayedUpdateAt) return;
  delayedUpdateAt = at;
  realmHooks.setTimeout(() => {
    delayedUpdateAt = Infinity;
    requestIntersectionUpdate();
  }, mathCeil(ms));   // (…not before it is due: a timer's delay is whole milliseconds, truncated)
}

// A scroll asks for a rendering update, the way it does in a browser: raise the pending flag; the render phase of the
// next step delivers.
export function scheduleIntersectionUpdate() {
  // (…a lazy image's too: the loop woken for the rendering update that resumes one the scroll brought near — dom-nodes.js
  // `resumeLazyImages`)
  if (dom.imageLazyPending(true)) wakeLoop();
  if (ioObservers.size === 0) return;
  requestIntersectionUpdate();
}
realmHooks.scheduleIntersectionUpdate = scheduleIntersectionUpdate;

// ── ResizeObserver ────────────────────────────────────────────────────────────────────────────
// A real one (Resize Observer §3), run at the rendering update after the style update and before the intersection
// observations (HTML "update the rendering"): each observation whose observed box's size differs from the one it last
// reported is gathered, deepest-first rounds broadcasting them until none deeper than the last round's shallowest is
// left — one still active there is skipped, and reported as the loop error. Its sizes are the layout's (geometry.rs
// `observed_sizes`), so a transform changes none.
//
// The ResizeObservers observing anything — the engine's (resize_observers.rs: their observations, in creation order,
// what each last reported, which a round found active or skipped), each named by the number `roCreate` gave it — and
// here, by that number, the objects whose callbacks a broadcast calls: held for as long as the engine holds them, so
// one observing nothing lives no longer than its references (§3.5).
const roObservers = new InternalMap();
// The pending flag, as the intersection observations' (above): raised by an observe() — the first observation is owed
// whatever the geometry — and by whatever can change a size (a DOM mutation, a viewport change); the update clears it.
function requestResizeUpdate() {
  if (roObservers.size === 0 || owed(OBSERVATIONS_RESIZE)) return;
  owe(OBSERVATIONS_RESIZE, true);
  wakeLoop();
}

// Its slots: the callback, and its number among the engine's.
const roOf = (o) => slotsOf(o, 'ResizeObserver');
// Where an observed box's `[inline, block]` sits among a target's sizes (resize_observation.rs: border, content,
// device-pixel content, then the content rect).
const OBSERVED_BOX = { 'border-box': 0, 'content-box': 2, 'device-pixel-content-box': 4 };
export const ResizeObserver = defineResizeObserver({
  construct(slots, callback) {
    slots.callback = callback;
    slots.id = dom.roCreate();
  },
  // (…a target observed again is observed anew, with the box it is given now, at the end of the list)
  observe(o, target, options) {
    const { id } = roOf(o);
    dom.roObserve(id, nidOf(target), OBSERVED_BOX[options.box], target);
    roObservers.set(id, o);
    requestResizeUpdate();
  },
  unobserve(o, target) {
    const { id } = roOf(o);
    if (!dom.roUnobserve(id, nidOf(target))) roObservers.delete(id);
  },
  disconnect(o) {
    const { id } = roOf(o);
    dom.roDisconnect(id);
    roObservers.delete(id);
  }
});
globalThis.ResizeObserver = ResizeObserver;

// An entry, and the sizes in it — made by the platform alone (no constructors).
const roEntryOf = (o) => slotsOf(o, 'ResizeObserverEntry');
export const ResizeObserverEntry = defineResizeObserverEntry({
  init(slots, target, contentRect, borderBoxSize, contentBoxSize, devicePixelContentBoxSize) {
    slots.target = target;
    slots.contentRect = contentRect;
    slots.borderBoxSize = borderBoxSize;
    slots.contentBoxSize = contentBoxSize;
    slots.devicePixelContentBoxSize = devicePixelContentBoxSize;
  }
});
globalThis.ResizeObserverEntry = ResizeObserverEntry;
const roSizeOf = (o) => slotsOf(o, 'ResizeObserverSize');
export const ResizeObserverSize = defineResizeObserverSize({
  init(slots, inlineSize, blockSize) {
    slots.inlineSize = inlineSize;
    slots.blockSize = blockSize;
  }
});
globalThis.ResizeObserverSize = ResizeObserverSize;

// "Broadcast active resize observations": each observer's entries — every size of the target, its content rect at its
// padding edge in physical axes, as the gather found them — to its callback, `this` the observer, an exception
// reported; the shallowest depth broadcast returned.
function broadcast(ids) {
  let shallowest = Infinity;
  for (let j = 0; j < ids.length; j++) {
    const id = ids[j];
    const o = roObservers.get(id);
    const active = o && dom.roTakeActive(id);
    if (!active) continue;
    const targets = active[0], z = active[1];
    shallowest = mathMin(shallowest, active[2]);
    const entries = listMap(targets, (target, i) => {
      const frozen = (k) => objectFreeze([new ResizeObserverSize(PLATFORM, z[i * 10 + k], z[i * 10 + k + 1])]);
      return new ResizeObserverEntry(
        PLATFORM,
        target,
        new DOMRectReadOnly(z[i * 10 + 6], z[i * 10 + 7], z[i * 10 + 8], z[i * 10 + 9]),
        frozen(0),
        frozen(2),
        frozen(4)
      );
    });
    if (!dom.roHolds(id)) roObservers.delete(id);
    const { callback } = roOf(o);
    try { reflectApply(callback, o, [entries, o]); }
    catch (e) {
      try { realmHooks.reportCallbackError(callback, e); } catch (_) { logThrew('ResizeObserver callback', e); }
    }
  }
  return shallowest;
}

// The rendering update's resize observation loop. A pass whose geometry generation has not moved since the last, with
// nothing observed since, has nothing active, so it returns at once.
let roLastGeneration = null;
export function updateResizeObservations() {
  if (dom.foreignObserved[0] !== 0) dom.foreignObservationsRan();
  if (roObservers.size === 0) { owe(OBSERVATIONS_RESIZE, false); return; }
  const gen = layoutGeneration();
  if (gen === roLastGeneration && !owed(OBSERVATIONS_RESIZE)) return;
  owe(OBSERVATIONS_RESIZE, false);
  // ("gather active observations at depth" the engine's, measuring each target in its document's layout:
  // resize_observers.rs `roGather`)
  let active = dom.roGather(0);
  while (active.length) active = dom.roGather(broadcast(active));
  // (…one left skipped is reported, and still active: the next update reports it — a pending update keeps it coming)
  if (dom.roSkipped()) {
    realmHooks.reportLoopError('ResizeObserver loop completed with undelivered notifications.');
    owe(OBSERVATIONS_RESIZE, true);
  }
  roLastGeneration = layoutGeneration();
}

// A DOM mutation, or a viewport change, asks for a rendering update for both kinds of observation: the geometry either
// observes may have moved.
realmHooks.scheduleObservations = function () {
  raiseObservations();
  // (…and the realms' whose observers observe another realm's node — a page's of a frame's element, a frame's of the
  // page's or a sibling's — whose updates a change here may owe a report, though it moves none of their generations:
  // each asked once until its update runs; whether there are any the engine's word, read with no call)
  if (dom.foreignObserved[0] !== 0) {
    for (let i = 0, list = dom.foreignObserversToAsk(); i < list.length; i++) {
      const realm = list[i];
      hooksOf(realmGlobalOf(realm))?.raiseObservations?.();
    }
  }
};
// …this realm's own pending flags raised — another realm's change asking (`foreignObserversToAsk`).
function raiseObservations() {
  if (ioObservers.size) requestIntersectionUpdate();
  if (roObservers.size) requestResizeUpdate();
}
realmHooks.raiseObservations = raiseObservations;
