// The performance timeline (High Resolution Time, Performance Timeline, User Timing, Resource Timing, Navigation Timing,
// Server Timing),
// generated from their IDL: the realm's `Performance` — its clock, mark / measure — the entries it records and the
// PerformanceObservers they are queued on, their state in slots; its entry buffers, its ids and its registered
// observers are the engine's (perf_timeline.rs), which names the entries and observers it holds by number, the objects
// kept here.
import { logThrew } from './console.js';
import { Event, EventTarget, installEventHandlerAttrs } from './events.js';
import { fireEvent } from './dispatch.js';
import { cloneFor } from './structured-clone.js';
import { PLATFORM, callbackRetired, pageList, slotsOf } from './webidl.js';
import {
  defineNotRestoredReasonDetails,
  defineNotRestoredReasons,
  definePerformance,
  definePerformanceObserver,
  definePerformanceObserverEntryList,
  definePerformanceEntry,
  definePerformanceMark,
  definePerformanceMeasure,
  definePerformancePaintTiming,
  definePerformanceNavigation,
  definePerformanceNavigationTiming,
  definePerformanceResourceTiming,
  definePerformanceServerTiming,
  definePerformanceTiming,
  definePerformanceTimingConfidence,
  defineVisibilityStateEntry
} from './generated/bindings.js';
import { DOMException } from './dom-exception.js';
import {
  builtList, dom, engineOf, listFilter, listMap, listPush, listSlice, listSort, newList, realmHooks
} from './engine.js';
import { objectFreeze, objectKeys, watchCollection } from './intrinsics.js';
import { BUFFER_FULL_TASK, OBSERVER_TASK, OBSERVER_REGISTERED } from './generated/engine/perf_timeline.js';
import { MARK_NEGATIVE, MARK_TIMING_IN_WORKER, MARK_TIMING_EMPTY } from './generated/engine/perf_timeline.js';

// The realm's current high resolution time and its time origin, the engine's (agent_clock.rs `perfNow`, `timeOrigin`): the
// clock `Date` reads too, coarsened — so `timeOrigin + now()` is what `Date.now()` reads, to a millisecond. (None before
// the engine is: a snapshot's build.)
const perfNow = () => (dom ? dom.perfNow() : 0);
const perfOrigin = () => (dom ? dom.timeOrigin() : 0);

// The driver's own reads of the clock (an event's timeStamp, a fetch's start), which no page's replacement of
// `performance` or `Performance.prototype.now` reaches.
realmHooks.performanceNow = perfNow;

// ── PerformanceEntry and the entry interfaces ──
// An entry's slots: its name, type, start time and duration, set when it is made, and its id and navigation id, when it
// is queued (0 until then: a `new PerformanceMark` is never queued); a mark's and a measure's detail, a resource's fields
// (see `recordResourceTiming`), each in its own interface's slots.
const entryOf = (o) => slotsOf(o, 'PerformanceEntry');
function initEntry(s, name, entryType, startTime, duration) {
  s.name = name;
  s.entryType = entryType;
  s.startTime = startTime;
  s.duration = duration;
  s.id = 0;
  s.navigationId = 0;
}
export const PerformanceEntry = definePerformanceEntry({
  init: initEntry,
  // (…a navigation's until its document's load ends, 0 till then)
  get_duration: (e) => (entryOf(e).entryType === 'navigation' ? navigationTime(e, 'loadEventEnd') : entryOf(e).duration)
});

// A detail, structured-cloned into this realm — a DataCloneError in the words of the operation it was handed to — or
// null for none.
const cloneDetail = (detail, prefix) => (detail == null ? null : cloneFor(prefix, detail));

// The PerformanceMark constructor (User Timing §2.2.1): no PerformanceTiming name in a Window, no negative start time,
// the start time now otherwise, and its detail cloned — or, made by the platform (mark()), what `createMark` made.
function initMark(s, made) {
  initEntry(s, made.name, 'mark', made.startTime, 0);
  s.detail = made.detail;
}
export const PerformanceMark = definePerformanceMark(PerformanceEntry, {
  init: initMark,
  construct: (s, markName, markOptions) => initMark(s, createMark(timeline, markName, markOptions, "Failed to construct 'PerformanceMark': "))
});
function createMark(t, name, options, prefix) {
  // (…a PerformanceTiming attribute's name the engine's to know: perf_timeline.rs `PERFORMANCE_TIMING_NAMES`)
  if (t.global.document && engineOf(t.global).perfTimingName(name)) {
    throw new DOMException(`${prefix}'${name}' is part of the PerformanceTiming interface, and cannot be used as a mark name.`, 'SyntaxError');
  }
  if (options.startTime !== undefined && options.startTime < 0) {
    throw new TypeError(`${prefix}'${name}' cannot have a negative start time.`);
  }
  const startTime = options.startTime !== undefined ? options.startTime : t.now();
  return { name, startTime, detail: cloneDetail(options.detail, prefix) };
}

export const PerformanceMeasure = definePerformanceMeasure(PerformanceEntry, {
  init(s, name, startTime, duration, detail) {
    initEntry(s, name, 'measure', startTime, duration);
    s.detail = detail;
  }
});

// A document's paint: `paintTime` its rendering update's, with no `presentationTime` (paint_timing.rs).
export const PerformancePaintTiming = definePerformancePaintTiming(PerformanceEntry, {
  init(s, name, time, navigationId, id) {
    initEntry(s, name, 'paint', time, 0);
    s.navigationId = navigationId;
    s.id = id;
    s.paintTime = time;
    s.presentationTime = null;
  }
});

// A state its document's visibility came to (HTML §6.2).
export const VisibilityStateEntry = defineVisibilityStateEntry(PerformanceEntry, {
  init(s, name, time, navigationId, id) {
    initEntry(s, name, 'visibility-state', time, 0);
    s.navigationId = navigationId;
    s.id = id;
  },
  // (…its members its own, which shadow the entry's)
  get_name: (e) => entryOf(e).name,
  get_entryType: (e) => entryOf(e).entryType,
  get_startTime: (e) => entryOf(e).startTime,
  get_duration: (e) => entryOf(e).duration
});

export const PerformanceServerTiming = definePerformanceServerTiming({
  init(s, name, duration, description) {
    s.name = name;
    s.duration = duration;
    s.description = description;
  }
});

// One fetched resource (Resource Timing Level 2). The driver's fetches are synchronous
// in-process Rack calls, so the network milestones are the fetch's start (a connection that
// exists already: DNS and connect take no time — CSS-Timing's "reused connection", every
// milestone equal to `fetchStart`) and its end; the sizes are the body's on the wire and
// decoded, `transferSize` the spec's body-plus-300 estimate, 0 for a fresh cache hit and the
// header estimate alone after a 304. A cross-origin response without a passing
// `Timing-Allow-Origin` exposes only `startTime` / `fetchStart` / `responseEnd` / `duration`
// (the timing-allow check), and an opaque one no status. No service worker routes a fetch: its router's milestones are
// 0, its sources empty.
const RESOURCE_TIMING_FIELDS = [
  'initiatorType', 'deliveryType', 'nextHopProtocol', 'workerStart', 'redirectStart', 'redirectEnd', 'fetchStart',
  'domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart',
  'finalResponseHeadersStart', 'firstInterimResponseStart', 'responseStart', 'responseEnd', 'workerRouterEvaluationStart',
  'workerCacheLookupStart', 'workerMatchedSourceType', 'workerFinalSourceType', 'transferSize', 'encodedBodySize',
  'decodedBodySize', 'responseStatus', 'renderBlockingStatus', 'contentType', 'contentEncoding', 'serverTiming'
];
const resourceOf = (o) => slotsOf(o, 'PerformanceResourceTiming');
export const PerformanceResourceTiming = definePerformanceResourceTiming(PerformanceEntry, {
  init(s, f) {
    initEntry(s, f.name, 'resource', f.startTime, f.responseEnd - f.startTime);
    s.f = f;
  },
  ...Object.fromEntries(listMap(RESOURCE_TIMING_FIELDS, (k) => [`get_${k}`, (r) => resourceOf(r).f[k]])),
  // (…a navigation's those of a response still coming, until it is in: a server that streams its page — `receiving`)
  get_responseEnd: (r) => (receiving(r) ? 0 : resourceOf(r).f.responseEnd),
  get_transferSize(r) {
    const { transferSize, encodedBodySize } = resourceOf(r).f;
    return receiving(r) ? transferSize - encodedBodySize : transferSize;
  },
  get_encodedBodySize: (r) => (receiving(r) ? 0 : resourceOf(r).f.encodedBodySize),
  get_decodedBodySize: (r) => (receiving(r) ? 0 : resourceOf(r).f.decodedBodySize)
});
// (…the attributes' record as the engine makes it, its Server-Timing metrics flat, each its PerformanceServerTiming)
function entryFields(f) {
  const metrics = newList();
  for (let i = 0; i < f.serverTiming.length; i += 3) listPush(metrics, new PerformanceServerTiming(PLATFORM, f.serverTiming[i], f.serverTiming[i + 1], f.serverTiming[i + 2]));
  f.serverTiming = objectFreeze(builtList(metrics));
  return f;
}

// ── Navigation Timing ──
// The document's navigation, which the engine times from the document's creation on (navigation_timing.rs): an entry, and
// Level 1's `performance.timing` and `performance.navigation`, each made as a script first asks for it. What came before
// the document is the entry's record, as a resource's (`RESOURCE_TIMING_FIELDS`); its load's times are read as they
// stand, 0 until reached.
const navigationOf = (o) => slotsOf(o, 'PerformanceNavigationTiming');
const navigationTime = (e, name) => engineOf(navigationOf(e).global).navigationTime(resourceOf(e).f.serial, name);
function receiving(e) {
  const navigation = navigationOf(e);
  return !!navigation && engineOf(navigation.global).navigationReceiving(resourceOf(e).f.serial);
}
const LOAD_TIMES = [
  'domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd'
];
const LEGACY_TIMES = [
  'navigationStart', 'unloadEventStart', 'unloadEventEnd', 'redirectStart', 'redirectEnd', 'fetchStart', 'domainLookupStart',
  'domainLookupEnd', 'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart', 'responseStart', 'responseEnd',
  'domLoading', ...LOAD_TIMES
];
export const PerformanceNavigationTiming = definePerformanceNavigationTiming(PerformanceResourceTiming, {
  init(s, global, f) {
    initEntry(s, f.name, 'navigation', 0, 0);
    s.id = f.navigationId;
    s.navigationId = f.navigationId;
    s.f = f;
    s.global = global;
  },
  get_unloadEventStart: (e) => resourceOf(e).f.unloadEventStart,
  get_unloadEventEnd: (e) => resourceOf(e).f.unloadEventEnd,
  ...Object.fromEntries(listMap(LOAD_TIMES, (k) => [`get_${k}`, (e) => navigationTime(e, k)])),
  get_type: (e) => resourceOf(e).f.type,
  get_redirectCount: (e) => resourceOf(e).f.redirectCount,
  // (…no navigation restarted by a Critical-CH header: client hints are not sent)
  get_criticalCHRestart: () => 0,
  // (…a page a traversal came back to: none is kept as it was left, a back/forward cache no part of the driver, which
  // its reasons say as HTML has a user agent's own said, `masked` — null for any other navigation, and in a frame)
  get_notRestoredReasons(e) {
    const s = navigationOf(e), { type, name } = resourceOf(e).f;
    if (type !== 'back_forward' || s.global.parent !== s.global) return null;
    return (s.notRestoredReasons ??= new NotRestoredReasons(
      PLATFORM, null, null, null, name, objectFreeze([new NotRestoredReasonDetails(PLATFORM, 'masked')]), objectFreeze(pageList())
    ));
  },
  get_confidence: (e) => (navigationOf(e).confidence ??= new PerformanceTimingConfidence(PLATFORM, 0, 'high'))
});
// Why a page a traversal came back to was made again (HTML "the NotRestoredReasons interface").
export const NotRestoredReasonDetails = defineNotRestoredReasonDetails({
  init(s, reason) { s.reason = reason; }
});
export const NotRestoredReasons = defineNotRestoredReasons({
  init(s, src, id, name, url, reasons, children) {
    s.src = src;
    s.id = id;
    s.name = name;
    s.url = url;
    s.reasons = reasons;
    s.children = children;
  }
});
// How much its times may be trusted: `high`, none of them randomized.
export const PerformanceTimingConfidence = definePerformanceTimingConfidence({
  init(s, randomizedTriggerRate, value) {
    s.randomizedTriggerRate = randomizedTriggerRate;
    s.value = value;
  },
  toJSON: (c) => ({ randomizedTriggerRate: c.randomizedTriggerRate, value: c.value })
});
const legacyEngineOf = (o, name) => engineOf(slotsOf(o, name).global);
const ofGlobal = (s, global) => { s.global = global; };
export const PerformanceTiming = definePerformanceTiming({
  init: ofGlobal,
  ...Object.fromEntries(listMap(LEGACY_TIMES, (k) => [`get_${k}`, (t) => legacyEngineOf(t, 'PerformanceTiming').legacyTiming(k)]))
});
export const PerformanceNavigation = definePerformanceNavigation({
  init: ofGlobal,
  get_type: (n) => legacyEngineOf(n, 'PerformanceNavigation').legacyNavigation()[0],
  get_redirectCount: (n) => legacyEngineOf(n, 'PerformanceNavigation').legacyNavigation()[1]
});

// ── the buffers ──
// A timeline's, the engine's (perf_timeline.rs): its marks and measures, and its resources in the spec's primary buffer
// with the secondary buffer that catches the overflow — each entry handed in with the facts it is filtered, ordered and
// looked up by, its slots' (which a page's `startTime` getter is none of), and kept here by the serial the engine gives
// it (`buffered`) until the engine lets it go. "Queue a PerformanceEntry" gives it its id and its document's most recent
// navigation's, and queues it on every observer of its type in the timeline's realm, buffer or no buffer (they are how a
// page reads a stream); what that leaves to queue, the realm's tasks.
function recordEntry(t, entry) {
  const e = entryOf(entry);
  const recorded = engineOf(t.global).perfRecord(e.entryType, e.name, e.startTime, !!t.global.document);
  e.navigationId = recorded[0];
  e.id = recorded[1];
  const tasks = recorded[2], serial = recorded[3];
  if (serial) t.buffered[serial] = entry;
  // (…the observers it goes to, after those)
  for (let i = 4; i < recorded.length; i++) {
    const queue = poOf(t.observers[recorded[i]]).queue;
    queue[queue.length] = entry;
  }
  if (tasks & OBSERVER_TASK) t.queueObserverTask();
  if (tasks & BUFFER_FULL_TASK) realmHooks.setTimeout(() => fireResourceBufferFull(t), 0);
}
// The entries the engine answers with, by their serials; and those it let go of, no more kept.
// (…records of no prototype by serial, read by index: a page's `Map` or `Array` methods none of a fetch's entry's steps)
// (…a navigation's, a paint's and a visibility state's, the engine's own records, made as they are first asked for)
const entriesOf = (t, serials) => listMap(serials, (serial) => (t.buffered[serial] ??= t.newRecorded(serial)));
const letGo = (t, serials) => { for (let i = 0; i < serials.length; i++) delete t.buffered[serials[i]]; };
// "Fire a buffer full event": give the page a chance to make room (raise the size, clear the
// buffer) for each batch of excess entries, and drop what it leaves no room for.
function fireResourceBufferFull(t) {
  for (let overflow = engineOf(t.global).perfOverflow(); overflow[0] > 0; overflow = engineOf(t.global).perfOverflow()) {
    const count = overflow[0], room = overflow[1];
    if (!room) fireEvent(t.owner, new Event('resourcetimingbufferfull'));
    const dropped = engineOf(t.global).perfCopyOverflow(count);
    if (dropped.length) { letGo(t, dropped); break; }
  }
}

// A fetch's entry, filed: what the fetch tells of it (`desc` — its name, initiator, start, response and the facts it
// overrides: resource_timing.rs `entry_op`) made the entry's attributes by the engine — what its timing allows and its
// response exposes against the document's origin, its sizes, its content type and coding, its Server-Timing — or none
// for a URL of no network scheme (data:, blob:, about:, javascript:).
function recordResourceTiming(desc) {
  const f = dom.resourceTimingEntry(desc);
  if (f === null) return null;
  const entry = new PerformanceResourceTiming(PLATFORM, entryFields(f));
  recordEntry(timeline, entry);
  return entry;
}
realmHooks.recordResource = recordResourceTiming;

// "Queue the navigation timing entry", its document's load over: on the observers of its type, which the engine names.
realmHooks.queueNavigationEntry = function () {
  const queued = dom.perfNavigationQueued();
  if (queued === null) return;
  const entry = entriesOf(timeline, [queued[0]])[0];
  for (let i = 2; i < queued.length; i++) listPush(poOf(timeline.observers[queued[i]]).queue, entry);
  if (queued[1] & OBSERVER_TASK) queueObserverTask();
};

// "Report paint timing", as a rendering update ends: the paints it is the first of on the observers of their type.
realmHooks.queuePaintEntries = () => queueRecorded(dom.perfPaints());
// …and "update the visibility state", the document made hidden.
realmHooks.queueHiddenEntry = () => queueRecorded(dom.perfHidden());
function queueRecorded(marked) {
  if (marked.length === 2 + marked[1]) return;
  const recorded = entriesOf(timeline, listSlice(marked, 2, 2 + marked[1]));
  for (let i = 2 + marked[1]; i < marked.length; i++) {
    for (let j = 0; j < recorded.length; j++) listPush(poOf(timeline.observers[marked[i]]).queue, recorded[j]);
  }
  if (marked[0] & OBSERVER_TASK) queueObserverTask();
}

// ── Performance ──
// A realm's timeline: one, made by the platform (`performance` below), its entry buffers and ids its realm's engine's
// (its global's `__dom`). Its slots: its realm's global and clock (its time origin and `now`), its buffered entries and
// registered observers by their numbers, and how its realm makes a measure and its navigation's objects and queues its
// observers' task — every
// method reading its own, so one called on a frame's `performance` answers with the frame's timeline, a measure() with
// one of the frame's PerformanceMeasures ("with this's relevant realm"; a mark is the current realm's, as the
// PerformanceMark constructor says, where Chrome makes the frame's).
const timelineOf = (o) => slotsOf(o, 'Performance');
const newMeasure = (name, startTime, duration, detail) => new PerformanceMeasure(PLATFORM, name, startTime, duration, detail);
function newRecorded(serial) {
  const made = dom.perfRecorded(serial);
  if (made !== null) return new (made[0] === 'paint' ? PerformancePaintTiming : VisibilityStateEntry)(PLATFORM, made[1], made[2], made[3], made[4]);
  return new PerformanceNavigationTiming(PLATFORM, globalThis, entryFields(dom.navigationEntry(serial)));
}
const newTiming = () => new PerformanceTiming(PLATFORM, globalThis);
const newLegacyNavigation = () => new PerformanceNavigation(PLATFORM, globalThis);
const MEASURE = "Failed to execute 'measure' on 'Performance': ";
// What "convert a mark to a timestamp" (User Timing §3.1, the engine's: perf_timeline.rs `mark_timestamp`) refused, as
// its error — the codes perf_timeline.rs `MARK_*`'s, MARK_NONE the one left.
function markRefusal(at, mark, name) {
  if (at === MARK_NEGATIVE) return new TypeError(`${MEASURE}'${name}' cannot have a negative time stamp.`);
  if (at === MARK_TIMING_IN_WORKER) return new TypeError(`${MEASURE}'${mark}' is part of the PerformanceTiming interface, which is not available in a worker.`);
  if (at === MARK_TIMING_EMPTY) {
    return new DOMException(`${MEASURE}'${mark}' is empty: either the event hasn't happened yet, or it would provide cross-origin timing information.`, 'InvalidAccessError');
  }
  return new DOMException(`${MEASURE}The mark '${mark}' does not exist.`, 'SyntaxError');
}
// …and what measure()'s options refused (`MEASURE_*`).
const MEASURE_REFUSALS = [
  null,
  '|end_mark| must not be passed.',
  "at least one of its 'start' or 'end' properties must be present.",
  "it must not have all of its 'start', 'duration', and 'end' properties defined"
];
// (…a timeline's engine bindings, whose state its buffers are)
const timelineEngineOf = (p) => engineOf(timelineOf(p).global);
export const Performance = definePerformance(EventTarget, {
  init(slots) {
    slots.global = globalThis;
    slots.origin = perfOrigin;
    slots.now = perfNow;
    slots.newMeasure = newMeasure;
    slots.newRecorded = newRecorded;
    slots.newTiming = newTiming;
    slots.newLegacyNavigation = newLegacyNavigation;
    slots.queueObserverTask = queueObserverTask;
    slots.buffered = { __proto__: null };
    slots.observers = { __proto__: null };
  },
  now: (p) => timelineOf(p).now(),
  get_timeOrigin: (p) => timelineOf(p).origin(),
  get_timing: (p) => (timelineOf(p).timing ??= timelineOf(p).newTiming()),
  get_navigation: (p) => (timelineOf(p).navigation ??= timelineOf(p).newLegacyNavigation()),
  // (Performance Timeline §2.1: "filter buffer map by name and type", in startTime order)
  getEntries: (p) => entriesOf(timelineOf(p), timelineEngineOf(p).perfEntries(undefined, undefined)),
  getEntriesByType: (p, type) => entriesOf(timelineOf(p), timelineEngineOf(p).perfEntries(type, undefined)),
  getEntriesByName: (p, name, type) => entriesOf(timelineOf(p), timelineEngineOf(p).perfEntries(type, name)),
  mark(p, markName, markOptions) {
    const t = timelineOf(p);
    const entry = new PerformanceMark(PLATFORM, createMark(t, markName, markOptions, "Failed to execute 'mark' on 'Performance': "));
    recordEntry(t, entry);
    return entry;
  },
  clearMarks: (p, markName) => letGo(timelineOf(p), timelineEngineOf(p).perfClear('mark', markName)),
  // The measure() steps (User Timing §3.1.3), the engine's (perf_timeline.rs `perfMeasure`): options — any of start /
  // end / duration / detail present — take no end mark, need a start or an end, and not all three; the end time the end
  // mark's, the end's, the start plus the duration, or now; the start time the start's, the end less the duration, the
  // start mark's, or 0 — each refusal its TypeError, or its mark's (`markRefusal`).
  measure(p, measureName, startOrMeasureOptions, endMark) {
    const t = timelineOf(p);
    const options = typeof startOrMeasureOptions === 'string' ? null : startOrMeasureOptions;
    const has = (k) => options !== null && options[k] !== undefined;
    const kind = options === null ? 0 : objectKeys(options).length ? 2 : 1;
    // (…the marks it may convert, by the place the engine names a refused one with)
    const marks = [
      endMark,
      has('start') ? options.start : undefined,
      has('end') ? options.end : undefined,
      has('duration') ? options.duration : undefined,
      options === null ? startOrMeasureOptions : undefined
    ];
    const answer = engineOf(t.global).perfMeasure(!!t.global.document, t.now(), kind, marks[0], marks[1], marks[2], marks[3], marks[4]);
    if (answer[0] > 0) {
      throw new TypeError(`${MEASURE}If a non-empty PerformanceMeasureOptions object was passed, ${MEASURE_REFUSALS[answer[0]]}`);
    }
    if (answer[0] < 0) throw markRefusal(answer[0], marks[answer[1] - 3], measureName);
    const startTime = answer[1], endTime = answer[2];
    const detail = has('detail') ? cloneDetail(options.detail, MEASURE) : null;
    const entry = t.newMeasure(measureName, startTime, endTime - startTime, detail);
    recordEntry(t, entry);
    return entry;
  },
  clearMeasures: (p, measureName) => letGo(timelineOf(p), timelineEngineOf(p).perfClear('measure', measureName)),
  // Resource Timing's buffer controls: the size takes effect at once (a raise during the
  // `resourcetimingbufferfull` handler makes room for the waiting entries).
  clearResourceTimings: (p) => { letGo(timelineOf(p), timelineEngineOf(p).perfClear('resource')); },
  setResourceTimingBufferSize: (p, maxSize) => { timelineEngineOf(p).perfSetResourceBufferSize(maxSize); },
  installEventHandlers: installEventHandlerAttrs
});
// …the realm's timeline (WindowOrWorkerGlobalScope's `performance`: window.js, and a worker's scope).
export const performance = new Performance(PLATFORM);
const timeline = timelineOf(performance);

// ── PerformanceObserver (Performance Timeline §6) ──
// Its slots: its realm's timeline (where it registers) and how its realm queues the observers' task, its callback, its
// number in the engine (`poCreate`), and the entries queued on it. Its type — 'multiple' (observe({entryTypes})) or
// 'single' (observe({type})), fixed by the first observe() — and its registration — the types it observes, whether the
// next callback reports dropped entries — are the engine's, in its realm's timeline, which keeps the observer by its
// number while it is registered; the callbacks run in a task (the performance timeline task source: a `Promise.then`
// queued after `mark()` runs before it, Chrome), once for everything queued.
// (…the entry types the engine's timeline supports, one frozen array for every read: perf_timeline.rs `perfEntryTypes`)
let supportedEntryTypes = null;
const poOf = (o) => slotsOf(o, 'PerformanceObserver');
// (…the engine's record of one let go of once it is collected: what it keeps past a disconnect(), its type)
const collectedObservers = new FinalizationRegistry((id) => { if (dom) dom.poForget(id); });
const PO_OBSERVE = "Failed to execute 'observe' on 'PerformanceObserver': ";
const MODIFIED = {
  multiple: 'This observer has performed observe({entryTypes:...}, therefore it cannot perform observe({type:...})',
  single: 'This PerformanceObserver has performed observe({type:...}, therefore it cannot perform observe({entryTypes:...})'
};
export const PerformanceObserver = definePerformanceObserver({
  construct(slots, callback) {
    const id = dom.poCreate();
    slots.timeline = timeline;
    slots.queueObserverTask = queueObserverTask;
    slots.callback = callback;
    slots.id = id;
    slots.queue = newList();
    watchCollection(collectedObservers, slots.owner, id);
  },
  // The observe() steps: entryTypes or type, not both nor neither (TypeError); any other member beside entryTypes ignored
  // — `buffered`, Event Timing's `durationThreshold` — where the text throws and Chrome and Firefox do not (the group
  // agreed to follow them: w3c/performance-timeline#215); the observer's type fixed by its first call
  // (InvalidModificationError to change it); unsupported types ignored — none left, no observation; `buffered` (with
  // `type`) delivering the entries already in the buffer of that type — how a page observes the resources it loaded
  // before it subscribed.
  observe(o, options) {
    const s = poOf(o);
    if (options.entryTypes === undefined && options.type === undefined) {
      throw new TypeError(PO_OBSERVE + 'An observe() call must include either entryTypes or type arguments.');
    }
    if (options.entryTypes !== undefined && options.type !== undefined) {
      throw new TypeError(PO_OBSERVE + 'An observe() call must not include both entryTypes and type arguments.');
    }
    const multiple = options.entryTypes !== undefined;
    const types = multiple ? options.entryTypes : [options.type];
    const buffered = !multiple && options.buffered ? options.type : undefined;
    const t = s.timeline;
    const observed = engineOf(t.global).poObserve(s.id, types, multiple, buffered);
    // (…the other type its first observe() fixed: the engine's)
    if (observed === null) throw new DOMException(PO_OBSERVE + MODIFIED[multiple ? 'single' : 'multiple'], 'InvalidModificationError');
    const tasks = observed[0], serials = listSlice(observed, 1);
    if (tasks & OBSERVER_REGISTERED) t.observers[s.id] = o;
    for (let i = 0, list = entriesOf(t, serials); i < list.length; i++) {
      const entry = list[i];
      listPush(s.queue, entry);
    }
    if (tasks & OBSERVER_TASK) s.queueObserverTask();
  },
  disconnect(o) {
    const s = poOf(o);
    engineOf(s.timeline.global).poDisconnect(s.id);
    delete s.timeline.observers[s.id];
    s.queue = newList();
  },
  takeRecords(o) {
    const s = poOf(o);
    const queue = s.queue;
    s.queue = newList();
    return builtList(queue);
  },
  get_supportedEntryTypes: () => (supportedEntryTypes ??= objectFreeze(dom.perfEntryTypes(!!globalThis.document)))
});
// "Queue the PerformanceObserver task": one at a time, which calls back every registered observer with entries queued,
// in the order they registered — each with its entry list, the observer (and `this`) and, the first time since an
// observe(), the count of entries dropped from the full buffers of its types.
function queueObserverTask() {
  realmHooks.setTimeout(() => {
    const ids = dom.poTask();
    for (let i = 0; i < ids.length; i++) {
      const id = ids[i], o = timeline.observers[id];
      const s = o && poOf(o);
      if (!s || s.queue.length === 0) continue;
      const entries = s.queue;
      s.queue = newList();
      const droppedEntriesCount = dom.poDroppedEntries(id);
      if (callbackRetired(s.callback)) continue;
      const callbackOptions = droppedEntriesCount !== null ? { droppedEntriesCount } : {};
      try { dom.callWatched(s.callback, o, new PerformanceObserverEntryList(PLATFORM, entries), o, callbackOptions); }
      catch (e) {
        try { realmHooks.reportCallbackError(s.callback, e); } catch (_) { logThrew('PerformanceObserver callback', e); }
      }
    }
  }, 0);
}

// A PerformanceObserverEntryList: the entries a callback was given, filtered by type / name — by their slots — in
// startTime order, as "filter buffer by name and type" sorts them.
const listOf = (o) => slotsOf(o, 'PerformanceObserverEntryList');
// (…by the slots, which a page's `startTime` getter is none of)
const byStartTime = (a, b) => entryOf(a).startTime - entryOf(b).startTime;
const filterEntries = (l, type, name) => listSort(listFilter(listOf(l).entries, (entry) => {
  const e = entryOf(entry);
  return (type === undefined || e.entryType === type) && (name === undefined || e.name === name);
}), byStartTime);
export const PerformanceObserverEntryList = definePerformanceObserverEntryList({
  init(slots, entries) {
    slots.entries = entries;
  },
  getEntries: (l) => filterEntries(l, undefined, undefined),
  getEntriesByType: (l, type) => filterEntries(l, type, undefined),
  getEntriesByName: (l, name, type) => filterEntries(l, type, name)
});

