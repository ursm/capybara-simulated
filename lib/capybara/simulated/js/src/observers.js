import { observationsAskable } from './generations.js';
import { logThrew }                    from './console.js';
import { DOMRectReadOnly, readOnlyRectFrom } from './geometry.js';
import { PLATFORM, slotsOf, freeze } from './webidl.js';
import {
  defineIntersectionObserver,
  defineIntersectionObserverEntry,
  defineResizeObserver,
  defineResizeObserverEntry,
  defineResizeObserverSize
} from './generated/bindings.js';
import { wakeLoop }                    from './timers.js';
import { nidOf } from './node-identity.js';
import { builtList, dom, hostSteps, listMap, newList, realmHooks } from './engine.js';
import { InternalMap, mathMin, numberIsNaN, objectFreeze, reflectApply } from './intrinsics.js';
import { BAD_ROOT_MARGIN, BAD_SCROLL_MARGIN } from './generated/engine/intersection.js';
import { BOX_BORDER, BOX_CONTENT, BOX_DEVICE_PIXEL_CONTENT } from './generated/engine/resize_observers.js';
import { INTERSECTION } from './generated/engine/observations.js';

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

// What the engine's `ioOptions` refused, as the constructor's exception: a rootMargin or scrollMargin "parse a margin"
// refused (intersection.rs `parse_margin`), …
function optionsRefusal(code) {
  if (code === BAD_ROOT_MARGIN || code === BAD_SCROLL_MARGIN) {
    const name = code === BAD_ROOT_MARGIN ? 'rootMargin' : 'scrollMargin';
    return new SyntaxError(`Failed to construct 'IntersectionObserver': ${name} must be specified in pixels or percent.`);
  }
  return new RangeError("Failed to construct 'IntersectionObserver': Threshold values must be numbers between 0 and 1");
}

// IntersectionObserver delivery is FRAME-PACED, exactly as in a browser: every
// producer — `observe()`'s spec-mandated initial notification, a scroll, a DOM
// mutation — only OWES the observations (observations.rs: a flag of the realm's
// that keeps its event loop stepping, so an otherwise idle page still gets a step and
// its entries), and the one site entries are queued at is the rendering update's intersection step (intersection_observers.rs
// `ioUpdate`, timers.js `RENDER_INTERSECTION`), whose task notifies them.
//
// An eager microtask was a livelock: an app whose IO callback re-renders
// and re-observes its target (Discourse's composer-image-node) looped
// callback → mutate → observe → initial-callback unboundedly inside ONE
// microtask checkpoint, each round forcing a fresh layout pass — the ProseMirror
// composer spun thousands of passes inside a single `runLoopStep`. With
// entries queued once per step, that app loop advances one round per frame, which
// is what a browser's cadence imposes on it.

// Its slots: the callback, root, its options as the engine made them (intersection.rs `ioOptions`: the root margin
// parsed, both margins serialized, the thresholds a frozen list, ascending, the delay), trackVisibility, its number
// among the engine's (which keeps its targets' registrations), and the entries queued for the callback, which
// `takeRecords()` takes.
const ioOf = (o) => slotsOf(o, 'IntersectionObserver');
export const IntersectionObserver = defineIntersectionObserver({
  construct(slots, callback, options) {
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
    slots.callback = callback;
    slots.root = options.root;
    slots.rootNid = options.root === null ? -1 : nidOf(options.root);
    slots.margins = made[0];
    slots.rootMargin = made[1];
    slots.scrollMargin = made[2];
    slots.thresholds = freeze(made[3]);
    slots.delay = made[4];
    slots.trackVisibility = options.trackVisibility;
    slots.id = dom.ioCreate();
  },
  // (…the initial notification at the NEXT rendering update, never inside observe(): the engine owes it)
  observe(o, target) {
    const s = ioOf(o);
    if (dom.ioObserve(s.id, nidOf(target), target, s.rootNid, s.margins, s.thresholds, s.trackVisibility, s.delay)) ioObservers.set(s.id, o);
  },
  unobserve(o, target) {
    const { id } = ioOf(o);
    if (!dom.ioUnobserve(id, nidOf(target))) ioObservers.delete(id);
  },
  disconnect(o) {
    const { id } = ioOf(o);
    if (!dom.ioDisconnect(id)) ioObservers.delete(id);
  },
  takeRecords(o) {
    const { id } = ioOf(o);
    const entries = takenEntries(id);
    if (!dom.ioHolds(id)) ioObservers.delete(id);
    return entries;
  }
});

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
// "Notify intersection observers", the task the engine queues (intersection_observers.rs `queue_notify_task`): every
// observer with entries queued (`ioNotifyList`), its callback invoked with them, `this` the observer, an exception it
// throws reported. The entries of every observer are queued before any callback runs, so one's callback can take
// another's records.
hostSteps.notifyIntersectionObservers = () => {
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
};

// The spec's "update intersection observations" step, run from the RENDERING UPDATE — once per
// frame, not once per DOM mutation. That placement is both the spec's and the affordable one: each
// pass is real geometry now, and firing it from every mutation batch made an app-scale page
// unusable (a Discourse slice went from ~6 min to over 10 and tripped the script timeout) while
// amplifying the render → observe → render loop app headers have to latch against. It is the engine's
// (intersection_observers.rs `ioUpdate`, which timers.js runs): a pass owed nothing whose layout generation hasn't moved
// returns at once; one that runs lays out the documents it measures in and queues the notify task — and where its
// delay skipped a target, sets a timer, whose task is this: the update owed, once the delay is over.
hostSteps.intersectionDelayOver = () => dom.ioDelayOver();

// A scroll asks for a rendering update, the way it does in a browser: the intersection observations owed; the render
// phase of the next step delivers.
export function scheduleIntersectionUpdate() {
  // (…a lazy image's too: the loop woken for the rendering update that resumes one the scroll brought near — dom-nodes.js
  // `resumeLazyImages`)
  if (dom.imageLazyPending(true)) wakeLoop();
  if (observationsAskable()) dom.observationsOwed(INTERSECTION);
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

// Its slots: the callback, and its number among the engine's.
const roOf = (o) => slotsOf(o, 'ResizeObserver');
// Where an observed box's `[inline, block]` sits among a target's sizes (resize_observers.rs `BOX_*`).
const OBSERVED_BOX = {
  __proto__: null,
  'border-box': BOX_BORDER,
  'content-box': BOX_CONTENT,
  'device-pixel-content-box': BOX_DEVICE_PIXEL_CONTENT
};
export const ResizeObserver = defineResizeObserver({
  construct(slots, callback) {
    slots.callback = callback;
    slots.id = dom.roCreate();
  },
  // (…a target observed again is observed anew, with the box it is given now, at the end of the list — and its first
  // observation owed by the engine, whatever the geometry)
  observe(o, target, options) {
    const { id } = roOf(o);
    dom.roObserve(id, nidOf(target), OBSERVED_BOX[options.box], target);
    roObservers.set(id, o);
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
const roSizeOf = (o) => slotsOf(o, 'ResizeObserverSize');
export const ResizeObserverSize = defineResizeObserverSize({
  init(slots, inlineSize, blockSize) {
    slots.inlineSize = inlineSize;
    slots.blockSize = blockSize;
  }
});

// "Broadcast active resize observations", a round of the engine's loop (resize_observers.rs `roUpdate`): each observer's
// entries — every size of the target, its content rect at its padding edge in physical axes, as the gather found them
// — to its callback, `this` the observer, an exception reported; the shallowest depth broadcast returned.
hostSteps.broadcastResizeObservations = function (ids) {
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
};
// …and one left skipped as the loop ends, reported.
hostSteps.resizeObservationsUndelivered = () => {
  realmHooks.reportLoopError('ResizeObserver loop completed with undelivered notifications.');
};

// A DOM mutation, or a viewport change, asks for a rendering update for both kinds of observation: the geometry either
// observes may have moved — this realm's owed where it has observers not owed yet, and the realms' whose observers
// observe another realm's node (a page's of a frame's element, a frame's of the page's or a sibling's), whose updates a
// change here may owe a report though it moves none of their generations: whether there are any the engine's word, read
// with no call (observations.rs `observationsChanged`).
realmHooks.scheduleObservations = function () {
  if (observationsAskable() || dom.foreignObserved[0] !== 0) dom.observationsChanged();
};
