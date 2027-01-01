// Web Workers — main-scope `new Worker(url)` spawns a Ruby thread
// that creates a fresh V8 Context (real isolate, no
// shared memory) and loads the worker script. Cross-isolate
// communication goes through the host; a postMessage's payload is a
// structured clone the engine carries out of one isolate and into
// the other (`encodeMessage`).
//
// Worker class wiring is installed per realm, by `initRealm()` (bridge.entry.js), which Ruby calls as it makes one.

import {
  ErrorEvent, Event, EventTarget, createMessageEvent, dispatchWithOnHandler, eventState,
  installEventHandlerAttrs, listenersOf, ofOrigin
} from './events.js';
import { logUncaught } from './console.js';
import { transferListFrom } from './bytes.js';
import { responseFromWire, serializeResponseWire, serializeResponseMeta } from './response-wire.js';
import {
  IntrinsicPromise,
  PLATFORM,
  bytesFromBase64,
  jsonParse,
  jsonStringify,
  promiseThen,
  promiseThenChained,
  rejectedPromise,
  resolvedPromise,
  slotsOf
} from './webidl.js';
import { parseURL } from './url-parse.js';
import { newAbortSignal, signalAbort } from './abort.js';
import {
  HANDLED_ANSWER, HANDLED_SETTLE, J_PRELOAD, J_WORKER_SCRIPT, SW_OUTCOME_NETWORK, SW_OUTCOME_NETWORK_ERROR, SW_OUTCOME_STREAMED, SW_ROUTE_CACHE, SW_ROUTE_NETWORK, SW_ROUTE_RACE, WORKER_MODULE
} from './constants.js';
import { obtainHost } from './obtain-host.js';
import { subresourceHost } from './subresource-host.js';
import { parseAPIURL } from './base-url.js';
import { askedWorker, atItsTime, clockNow, spentSince, windowTimeHere, closeEventLoop, followWindowClock, hostTask, hostWait, markWorkerRealm, queueTask, windowTimeNow } from './timers.js';
import { newEntangledPorts } from './message-port.js';
import { setCrossOriginIsolated } from './platform-globals.js';
import { ACROSS_AGENTS, FAILED_READ, deserializeWithTransfer, discardSerialization, serializeWithTransfer } from './structured-clone.js';
import {
  defineExtendableEvent,
  defineExtendableMessageEvent,
  defineFetchEvent,
  defineInstallEvent,
  defineClients,
  defineSharedWorker,
  defineWorker,
  defineClient,
  defineWindowClient
} from './generated/bindings.js';
import { headerListOf, setHeadersGuard } from './headers.js';
import { Request, requestOf, responseBytes, responseOf } from './fetch.js';
import { routerCacheMatch } from './cache-storage.js';
import { DOMException } from './dom-exception.js';
import { documentOrigin, realmURL } from './document-origin.js';
import {
  dom, eachChildRealm, hostObject, membersOf, hostSteps, listAt, listEach, listLength, listMap, listPush,
  newList, realmHooks, stepsOf
} from './engine.js';
import {
  arrayBufferIsView, arrayIsArray, bytesOfView, InternalMap, InternalSet, objectAssign,
  objectFreeze, stringLastIndexOf, stringSlice, stringStartsWith, viewBuffer, regExpTest
} from './intrinsics.js';
import { trustedScriptURL } from './trusted-types.js';

// The `error` a worker's failure fires at its Worker: a script's exception its global left unhandled, an ErrorEvent of
// its message and place (`__scripterror`, cancelable); a script that could not be fetched or run, a simple event.
function workerErrorEvent(e) {
  if (e.kind !== '__scripterror') return new Event('error');
  return new ErrorEvent('error', { __proto__: null, message: String(e.message), filename: String(e.filename || ''), lineno: e.lineno | 0, colno: e.colno | 0, error: null, cancelable: true });
}
// True iff blob URLs created here must be visible to ANOTHER isolate:
// the main scope has spawned a Worker or holds a service worker it may send
// one to, OR we ARE a worker (our blob URLs are inherently reachable by the
// owning page). Blob.createObjectURL gates its Ruby-side blob-registry byte IPC
// on this so the no-Worker fast path skips a btoa+host-fn per File pick.
let knowsServiceWorker = false;
export function hasWorkers() {
  return realmHooks.isWorker || knowsServiceWorker || workersByHandle.size > 0;
}
// …the first service worker this realm holds an object of: what it made before one that worker may be sent too.
export function meetServiceWorker() {
  if (knowsServiceWorker) return;
  knowsServiceWorker = true;
  hostSteps.fillBlobMarkers?.();
}

// A postMessage across isolates — to a worker, from one, over a port whose other end is in another, to the channels of a
// broadcast — WITH its transfer list: StructuredSerializeWithTransfer here, for another agent (structured-clone.js
// `ACROSS_AGENTS`: no SharedArrayBuffer, which no isolate here shares with another),
// the serialization carried out of the isolate by the engine (clone.rs `structuredExport`) — its bytes, a transferred
// ArrayBuffer's memory, each other transferable's form across, its WebAssembly.Modules' compiled modules — and the wire
// the host relays: its token, and the time it was sent at, which it lands no earlier than as it is read back (a worker's
// spin of 500 ms before it posted on a port is 500 ms on its receiver's clock — model time the receiver's clock did not
// follow, from any agent, on any channel), the last member of it, which the host restamps for another window's clock
// (Browser#restamped). A `broadcast` one is read by every channel it reaches — its token its bytes themselves, base64,
// which no registry need hold for readers it cannot count — any other once.
let sessionPartition = null;
const partition = () => (sessionPartition ??= hostObject.sessionPartition());
export function encodeMessage(data, transferList, broadcast = false) {
  const serialized = serializeWithTransfer(data, transferListFrom(transferList), ACROSS_AGENTS);
  const token = dom.structuredExport(serialized, partition(), broadcast);
  return '{"k":' + (typeof token === 'string' ? '"' + token + '"' : token) + ',"a":' + windowTimeNow() + '}';
}
// …and StructuredDeserializeWithTransfer it in this realm: the serialization brought into this isolate
// (clone.rs `structuredImport`), each transferable made of its form across — the channel end a MessagePort of this
// realm. The data, and the transferred MessagePorts: `event.ports`. One that cannot be read back here — a
// WebAssembly.Module of another agent cluster, a message its session let go of — is `failed`, its event a `messageerror`
// with no data and no ports (HTML), and what it brought in let go.
// …the time a message was sent at, which it is run at (timers.js `atItsTime`): its wire's `a`, the last member of it,
// read with no parse of the rest — 0 for none.
export function sentAt(str) {
  if (typeof str !== 'string') return 0;
  const i = stringLastIndexOf(str, '"a":');
  return i < 0 ? 0 : parseFloat(stringSlice(str, i + 4)) || 0;
}
realmHooks.sentAt = sentAt;
// (…the wires this realm has taken and is to read at their times — the messages of a port, of its owner, of a client —
// whose serializations are let go of where its worker ends before it reads them: `dropUnreadWires`, the host's as the
// worker's thread ends)
const unreadWires = new InternalSet();
export function awaitingRead(wire) {
  if (typeof wire === 'string') unreadWires.add(wire);
}
realmHooks.awaitingRead = awaitingRead;
hostSteps.dropUnreadWires = function () {
  listEach(membersOf(unreadWires), (wire) => dom.structuredDropWire(wire, partition()));
  unreadWires.clear();
};
export function decodeMessage(str) {
  unreadWires.delete(str);
  let serialized = -1;
  try {
    serialized = dom.structuredImport(jsonParse(str).k);
    if (serialized === -1) return FAILED_READ;
    const read = deserializeWithTransfer(serialized);
    serialized = -1;
    return read;
  } catch (_) {
    if (serialized !== -1) discardSerialization(serialized);
    return FAILED_READ;
  }
}
// A message read back here, encoded again to cross on — a port's held messages, as it is transferred — or, where it
// cannot be (it failed already, or holds what crosses no isolate), one that is read back as failed.
export function reencodeMessage(m) {
  if (m.failed) return 'null';
  try { return encodeMessage(m.data, m.ports); } catch (_) { return 'null'; }
}
realmHooks.reencodeMessage = reencodeMessage;
// The event a message read back fires: `message`, or `messageerror` where it could not be.
export const messageEventType = (m) => (m.failed ? 'messageerror' : 'message');
realmHooks.encodeMessage = encodeMessage;
realmHooks.decodeMessage = decodeMessage;

// ── Worker and SharedWorker (HTML §10.2.6), generated from their IDL ──
// A Worker — a window's, or a nested one a worker makes — and a SharedWorker, a window's, reached through its port.
// Their slots: the handle of the worker the host spawned (-1 once terminated), and a SharedWorker's port. Every one this
// realm or isolate made, by handle, for the host's deliveries (`deliverWorkerMessages`): a Worker the one of its
// handle, a shared worker's every SharedWorker connected to it from here.
// The promises of this service worker's `clients.claim()` calls, by number, resolved in the order the host applies the
// claims (`swClaimed`).
const claimsPending = new InternalMap();
let claimsMade = 0, claimsApplied = 0;
hostSteps.swClaimed = function () {
  const resolve = claimsPending.get(++claimsApplied);
  claimsPending.delete(claimsApplied);
  if (resolve) resolve(undefined);
};
const workersByHandle = new InternalMap();

// A worker's script URL, resolved against the CONSTRUCTING realm's own document base — the host would otherwise
// resolve it against the MAIN document (resolve_against_current), another directory for a frame's `new Worker('x.js')`
// (worker-client-id; the same unify as the relative <script src> fix) — or a nested worker's against its parent's
// script URL. One that does not parse is a SyntaxError (HTML "encoding-parse a URL").
function resolveWorkerUrl(url, iface) {
  const u = parseAPIURL(url);
  if (u === null) throw new DOMException(`Failed to construct '${iface}': Script at '${url}' cannot be parsed.`, 'SyntaxError');
  return u.href;
}
// The host's spawn of a worker of `url`, `shared` or not, made by this realm (worker_creation.rs), its handle — the blob
// URLs this isolate made with no other context to resolve them carried to the window's registry first: the worker may
// resolve them (blob.js). None of the spawn's real time is the creator's script time (`hostWait`, whole): the worker's
// thread started and its isolate begun meanwhile — 10 ms at rest, 70 under load — are the host's, which a browser's
// `new Worker()` returns before. Counted, they ran the creator's `Date` that far past the time its worker's clock begins
// at, the time it was made at, and the timers it had set that much late: a worker's message posted past a 200 ms import
// ran ahead of the page's 100 ms timer on a loaded machine.
// None for a document no longer fully active — a frame navigated, its old window's constructors still held — whose host
// went with it: an InvalidStateError, as Firefox throws (Chrome an InvalidAccessError). HTML's constructor steps check
// nothing of the kind, but a step merely missing is no rule against the engines' agreement that one throws.
function spawnWorker(url, shared, type, name, credentials) {
  if (!dom.documentFullyActive()) {
    throw new DOMException(`Failed to construct '${shared ? 'SharedWorker' : 'Worker'}': The document is not fully active.`, 'InvalidStateError');
  }
  hostSteps.fillBlobMarkers?.();
  const creation = dom.workerCreation(url, shared, type, name, credentials);
  const handle = hostWait(() => hostObject.workerSpawn(creation), true) | 0;
  // (…what refused its script reported from here, the call that asked for it, before the task its `error` is)
  dom.cspCollect();
  return handle;
}
// Resource Timing for a DEDICATED worker's own main-script fetch: a classic worker files an 'other' entry, a module
// worker a 'script' entry (resource-timing/initiator-type/workers) — in the creating realm's timeline (a window's, or a
// nested worker's parent's: resource-timing/resource_nested_dedicated_worker), begun as
// its constructor ran (`timing`, the kind and start its slots keep), as the worker's thread delivers the response's facts
// (`__timing`, Browser#run_worker: none for a shared worker's script, which is no document's subresource), as its fetch
// ends: `took` after it began.
function workerFetchEnd(worker, e) {
  const timing = slotsOf(worker, 'Worker')?.timing;
  return timing === undefined ? 0 : windowTimeNow() + timing[1] + e.took - realmHooks.performanceNow();
}
function recordWorkerTiming(worker, e) {
  const slots = slotsOf(worker, 'Worker'), timing = slots?.timing;
  if (timing === undefined || typeof realmHooks.recordResource !== 'function') return;
  slots.timing = undefined;
  const start = timing[1], passed = e.passed;
  const leg = passed ? [start + passed[0], start + passed[1]] : undefined;
  realmHooks.recordResource({ name: e.url, kind: timing[0], startTime: start, worker: leg, ...(e.answered ? { answer: e.meta } : { resp: e.meta }) });
}

defineWorker(EventTarget, {
  construct(slots, scriptURL, options) {
    const url = resolveWorkerUrl(trustedScriptURL(null, scriptURL, 'Worker constructor'), 'Worker');
    // (…its script's fetch begun as the worker spawns: its entry's start before)
    const started = realmHooks.performanceNow();
    const handle = spawnWorker(url, false, options.type, options.name, options.credentials);
    slots.handle = handle;
    if (handle > 0) workersByHandle.set(handle, [slots.owner]);
    // (…a window's on the window's clock — the step of the task that made it over, for the host to run the worker to
    // that time before the window goes on: its script fetched and run in parallel with its maker, not behind the
    // window's later tasks; `askedWorker`; its script's fetch in its maker's timeline, a nested one's its parent
    // worker's)
    if (!realmHooks.isWorker) {
      followWindowClock();
      askedWorker();
    }
    slots.timing = [J_WORKER_SCRIPT | (options.type === 'module' ? WORKER_MODULE << 8 : 0), started];
  },
  postMessage_message_transfer: (worker, message, transfer) => postToWorker(slotsOf(worker, 'Worker').handle, message, transfer),
  postMessage_message_options: (worker, message, options) => postToWorker(slotsOf(worker, 'Worker').handle, message, options.transfer),
  // (…its thread let go of by the host, joined for up to a grace and stopped past it, none of it the caller's script
  // time, as `spawnWorker`'s is not: a browser's `terminate()` returns at once, where a busy worker's ran the page's
  // `Date` 50 ms on)
  terminate(worker) {
    const w = slotsOf(worker, 'Worker');
    if (w.handle <= 0) return;
    hostWait(() => hostObject.workerTerminate(w.handle), true);
    workersByHandle.delete(w.handle);
    w.handle = -1;
  },
  installEventHandlers: installEventHandlerAttrs
});
// What a page posts to a worker, serialized for its inbox — which the worker takes at the time it was posted at:
// `askedWorker`.
function postToWorker(handle, message, transfer) {
  if (handle <= 0) return;
  hostObject.workerPostToWorker(handle, encodeMessage(message, transfer));
  askedWorker();
}

// A SharedWorker's port is one end of a channel whose other end — the inside port — goes to the worker with the
// connection, which its `connect` event carries (HTML "run a worker"); what either posts crosses as any transferred
// port's messages do — the worker the host spawned, or the one already running of its URL and name (Browser#
// worker_spawn), which takes the connection as one more. A shared worker's script is not a document subresource, so it
// files no Resource Timing entry (resource-timing/shared-worker-rt-entry).
defineSharedWorker(EventTarget, {
  construct(slots, scriptURL, options) {
    const { type, name, credentials } = typeof options === 'string' ? { type: 'classic', name: options, credentials: 'same-origin' } : options;
    const handle = spawnWorker(resolveWorkerUrl(trustedScriptURL(null, scriptURL, 'SharedWorker constructor'), 'SharedWorker'), true, type, name, credentials);
    const ports = newEntangledPorts(), outside = ports[0], inside = ports[1];
    slots.handle = handle;
    slots.port = outside;
    followWindowClock();
    if (handle > 0) {
      const connected = workersByHandle.get(handle);
      if (connected) listPush(connected, slots.owner);
      else workersByHandle.set(handle, [slots.owner]);
      postToWorker(handle, null, [inside]);
    }
  },
  installEventHandlers: installEventHandlerAttrs
});

// The host's deliveries of what this realm's or isolate's workers sent: each `{handle, kind:'message', data}` (a JSON
// string) a message at its Worker, `{handle, kind:'__error' | '__scripterror', …}` an error at its Worker or
// SharedWorker (a SharedWorker's messages come through its port), or `{handle, kind:'__timing', url, took, meta, passed, answered}` its script
// fetch's Resource Timing entry. A window realm fans what it could not place out to its child realms: a worker made
// INSIDE a frame keeps its entry there (worker_spawn is a host fn on the browser, but `new Worker` ran in the frame
// realm), while the Ruby drain delivers via the MAIN realm; each child handles its own and recurses, so a worker in a
// nested frame is reached too — and a shared worker's on to them all the same, a SharedWorker of a frame connected to it
// as well.
// Each one is a task of its own (HTML: a message posted to a port is queued as a task), its microtasks and the task's
// end steps — a transaction it made going inactive — run before the next: a batch the host pulled at once had run as one
// task, where a transaction one message made was still active at the next.
const deliverWorkerEvent = hostTask(function (worker, e) {
  if (e.kind === '__timing') {
    recordWorkerTiming(worker, e);
  } else if (e.kind === '__error' || e.kind === '__scripterror') {
    const ev = workerErrorEvent(e);
    // A script's exception its Worker's `error` did not cancel is reported again one level up, as if it had occurred in
    // the global scope the Worker object is in (HTML "runtime script errors" of a dedicated worker) — Chrome's parent
    // `onerror` firing after the Worker's `error`, for a classic and a module worker alike. (…a shared worker's no further:
    // Chrome and Firefox)
    if (dispatchWithOnHandler(worker, ev) && e.kind === '__scripterror' && slotsOf(worker, 'SharedWorker') === undefined) hostSteps.reportWorkerScriptError(ev.message, ev.filename, ev.lineno, ev.colno);
  } else {
    const m = decodeMessage(e.data);
    dispatchWithOnHandler(worker, createMessageEvent(messageEventType(m), { data: m.data, ports: m.ports }));
  }
});
hostSteps.deliverWorkerMessages = function (events) {
  if (!events || !events.length) return 0;
  let n = 0;
  const unhandled = newList();
  for (let i = 0; i < events.length; i++) {
    const e = events[i];
    const workers = workersByHandle.get(e.handle | 0);
    if (!workers || slotsOf(workers[0], 'SharedWorker') !== undefined) unhandled[unhandled.length] = e;
    if (!workers) continue;
    // (…its script's load that failed a task queued behind the violation of the policy that blocked it: csp.rs `collect`)
    if (e.kind === '__error') {
      dom.cspCollect();
      queueTask(() => listEach(workers, (worker) => deliverWorkerEvent(worker, e)));
      n++;
      continue;
    }
    // (…at the time it was posted at: timers.js `atItsTime`)
    atItsTime('w' + (e.handle | 0), e.kind === '__timing' ? workerFetchEnd(workers[0], e) : sentAt(e.data), () => { for (let j = 0; j < workers.length; j++) { const worker = workers[j]; deliverWorkerEvent(worker, e); } });
    n++;
  }
  if (unhandled.length) {
    eachChildRealm(g => {
      n += stepsOf(g)?.deliverWorkerMessages(unhandled) || 0;
      return undefined;   // visit every child (accumulate), never short-circuit
    });
  }
  return n;
};

// `importScripts(url, ...)`, the Web Worker API's synchronous script include — Tesseract.js's blob-bundled bootstrapper
// does `importScripts('worker.min.js')` first thing: each script fetched on the worker's own thread and run at its
// global scope.
export function importScripts(...given) {
  const urls = listMap(given, (url) => trustedScriptURL(null, url, 'WorkerGlobalScope importScripts'));
  // importScripts is CLASSIC-worker-only: a module worker throws a TypeError
  // (HTML "importing scripts and libraries": module workers must use import()).
  if (dom.moduleWorker()) {
    throw new TypeError("Failed to execute 'importScripts' on 'WorkerGlobalScope': Module scripts don't support importScripts().");
  }
  // importScripts resolves each URL against the WORKER SCRIPT's URL (self.location) — every one of them before any is
  // fetched, one that does not parse a SyntaxError. (`rackFetch` resolves relative URLs against the parent page
  // instead, so resolve here first — the executor-worker's `importScripts('./dispatcher.js')` must hit the worker's own
  // directory, not the opener document's.)
  const base = realmURL() || null;
  const records = listMap(urls, (u) => {
    const href = parseURL(u, base)?.href;
    if (href === undefined) {
      throw new DOMException(`Failed to execute 'importScripts' on 'WorkerGlobalScope': The URL '${u}' is invalid.`, 'SyntaxError');
    }
    return href;
  });
  // Each fetched and run in turn — what it answers the engine's (worker_import.rs `workerImport`: a service worker's
  // script resource map first, a data: or blob: URL's own body, the Update probe's response, a controlling service
  // worker's answer, the network's; judged as a worker-imported script, muted where it is of another origin; the
  // Resource Timing entry its fetch files, which a load that failed files too).
  for (let i = 0; i < records.length; i++) {
    const url = records[i];
    const imported = dom.workerImport(url, obtainHost(), realmHooks.performanceNow());
    if (imported === null) throw importFailed(url);
    if (imported[2] !== undefined) realmHooks.recordResource(imported[2]);
    if (imported[0] === null) throw importFailed(url);
    runImportedScript(url, imported[0], imported[1], imported[3]);
  }
}
// …one, run as a classic Script of the worker's realm, named its URL (script.rs `runClassicScript`) — its top-level
// const/let/class in the worker's shared global lexical environment, where later code sees them (dispatcher.js's
// `const send`/`receive`), the `import()`s it makes referred by it — what it throws rethrown (HTML "run a classic script" with rethrow errors): a muted one's as a
// NetworkError, which tells nothing of it.
function runImportedScript(url, src, muted, referring) {
  try {
    dom.runClassicScript(url, src, referring);
  } catch (e) {
    throw muted ? importFailed(url) : e;
  }
}
// …and what one that failed to load throws.
const importFailed = (url) => new DOMException(`Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '${url}' failed to load.`, 'NetworkError');

// The worker's postMessage, to its owner (the main thread) — a dedicated worker's global's (worker-globals.js).
export function postToOwner(data, transferList) {
  hostObject.workerPostMessage(encodeMessage(data, transferList));
}
// `self.close()` — a worker shuts itself down. The currently-running script still runs to completion (so a
// `close(); …; postMessage(x)` sequence still delivers x), but no task queued runs after it, and the host loop stops
// pulling further messages once it sees the flag.
export function closeWorker() {
  realmHooks.workerClosed = true;
  closeEventLoop();
}
// A service worker's scope state, which its ServiceWorkerGlobalScope members answer (worker-globals.js): its clients, its
// registration and the ServiceWorker it is, set up as its scope is (`installServiceWorkerScope`) — the last two
// sw-client.js's, as any global's are (the hook `realmHooks.serviceWorkerObjects`, which imports this module).
export const swScope = { clients: null, registration: null, serviceWorker: null };

// The init of an event the platform makes, its arguments already what a conversion would give: Event's members, and
// `members` its own.
// A worker's answer that lets its request through to the network, on the wire (worker_host.rs `FALLTHROUGH`).
const FELL_THROUGH = '{"fallthrough":true}';
const platformInit = (members) => ({ bubbles: false, cancelable: false, composed: false, ...members });
// A `message` event on the SW global — an ExtendableMessageEvent, NOT a plain MessageEvent: SW message handlers may
// `event.waitUntil(...)`. Its data as it is, a postMessage(undefined)'s too.
function deliverMessage(m, source, origin) {
  const init = platformInit({ data: m.data, origin, lastEventId: '', source, ports: m.ports });
  const ev = ofOrigin(new ExtendableMessageEvent(PLATFORM, messageEventType(m), init), origin);
  dispatchExtendable(ev);
  // An unsettled `event.waitUntil(...)` EXTENDS this worker's lifetime: while any are
  // pending, an installed successor must keep waiting — even past skipWaiting —
  // until they settle (activation.https: the in-flight 'wait' request holds the new
  // version in `waiting`; 'go' releases it). Each such event is one hold of the engine's registry, let go as its
  // promises settle (sw_registry.rs "extended": the last one let go, a try-activate).
  const state = eventState(ev);
  if (dom.extAwait(state.lifetime) < 0) {
    try { hostObject.swExtended(true); } catch (_) {}
    state.extensionsSettled = () => {
      try { hostObject.swExtended(false); } catch (_) {}
    };
  }
}
// `skipWaiting()` lets an installed worker activate without waiting for the outgoing one to lose its controllees. The
// waiting slot lives on the CLIENT side (per-realm registration objects), so the request rides the outbox like claim().
// The promise of a worker that waits is resolved once Try Activate is over (SW §4.1.4): its activate event dispatched, or
// nothing activated for now; any other's has nothing to wait for.
let skipsWaiting = newList();
export function skipWaiting() {
  return hostObject.swSkipWaitingRequest() ? new IntrinsicPromise((resolve) => { skipsWaiting[skipsWaiting.length] = resolve; }) : resolvedPromise();
}
hostSteps.swSkipWaited = function () {
  const resolves = skipsWaiting;
  skipsWaiting = newList();
  listEach(resolves, (resolve) => resolve(undefined));
};

// The worker this realm is, latched as its scope is installed, out of a page's reach: its KIND — 'dedicated', 'shared'
// or 'service' — and its name (WorkerOptions'); null in a window's realm.
export let workerKind = null;
export let workerName = '';

// Worker-scope install — called by `V8Runtime.build_worker` after host
// fns are attached, so the worker-scope shape only appears in actual
// worker isolates.
hostSteps.installWorkerScope = function (kind, name, isolated, secure) {
  workerKind = kind;
  workerName = name;
  setCrossOriginIsolated(isolated);
  dom.setWorkerSecure(secure);
  realmHooks.isWorker = true;
  markWorkerRealm();
  // Cross-isolate MessagePort channels route through the worker OUTBOX (a worker thread can't call
  // the browser directly), in place of the window's plumbing message-port.js defines.
  realmHooks.portRemotePost = function (end, dataStr) { hostObject.workerPortPost(end, dataStr); };
  realmHooks.portEndHere    = function (end) { hostObject.workerPortEndHere(end); };
  realmHooks.portEndGone    = function (end, held) { hostObject.workerPortEndGone(end, held); };
  realmHooks.portEndClosed  = function (end) { hostObject.workerPortEndClosed(end); };
  realmHooks.portRedeliver  = function (end, dataStr) { hostObject.workerPortRedeliver(end, dataStr); };
  // The worker's global scope (worker-globals.js) — and none of the Window's members, which only a window's realm
  // installs: Emscripten (Tesseract.js's wasm wrapper) tells a worker by `typeof window` + `typeof importScripts`, and a
  // worker-side feature-detect of `open` / `focus` must not find a browsing context's.
  realmHooks.installWorkerGlobals();
  // Cheap host-callable reader for the close flag — the worker run-loop polls it
  // each tick via `c.call` (not a string `eval`, which would recompile per tick).
  hostSteps.workerClosedRead = function () { return !!realmHooks.workerClosed; };
};

// ── A service worker's clients and events (Service Workers §4, generated from their IDL) ──
// Made at module level, exposed only in a ServiceWorkerGlobalScope (`installServiceWorkerScope`).

// Client and WindowClient (§4.2, §4.3) — `event.source` of a `message`, and `clients.matchAll()` entries: a window or
// worker the SW can post back to. `postMessage` routes to the host, which delivers to that client's
// `navigator.serviceWorker` 'message'. The clients are the host's registry's (sw_registry.rs: every context of the
// session, its controller, the focus), which `clients.get()` / `matchAll()` ask for this worker — of its origin, with
// whether THIS worker controls each and whether it counts as focused. A client's slots: its id, URL, type and frame type,
// and its focus state as it was when this object reflected it (§4.3: a WindowClient's).
// `clientObject` keeps one object per id here; `clientFor` only fills in a sender the registry hasn't reached yet, so
// `event.source` is never missing.
const clientOf = (o) => slotsOf(o, 'Client');
const clientsById = new InternalMap();
// (…the `clients.get` calls waiting on a client not execution ready yet, and the reserved clients of the navigations whose
// fetch events this worker has not answered yet, are the engine's: service_worker.rs `swClientWait`, `swReserving`)
function initClient(s, id, url, type, frameType, focused) {
  s.id = String(id);
  s.url = url || '';
  s.type = type || 'window';
  s.frameType = frameType || 'top-level';
  s.focused = !!focused;
}
// (…an uncloneable message, or a bad transfer list, the caller's DataCloneError — not a `null` delivered)
function postToClient(client, message, transfer) {
  const payload = encodeMessage(message, transfer);
  try { hostObject.swPostToClient(clientOf(client).id, payload); } catch (_) {}
}
const Client = defineClient({
  init: initClient,
  postMessage_message_transfer: (client, message, transfer) => postToClient(client, message, transfer),
  postMessage_message_options: (client, message, options) => postToClient(client, message, options.transfer)
});
// A client that is a window (rather than a worker) also exposes its visibility and focus, and can be navigated.
// In-flight WindowClient.navigate() calls, keyed by the id carried on the outbox request and echoed back on the reply.
const pendingNavigations = new InternalMap();
let navSeq = 0;
const WindowClient = defineWindowClient(Client, {
  init: initClient,
  // Every browsing context this driver runs is on screen — there is no minimized window, no background tab, and no way
  // to hide a document — so a window client is `visible`.
  get_visibilityState: () => 'visible',
  // A window is focused only on a user's activation — a notification click — which nothing here ever gives a service
  // worker: an InvalidAccessError, as openWindow's (§4.3.4).
  focus: () => rejectedPromise(new DOMException('Not allowed to focus a window.', 'InvalidAccessError')),
  // Navigate the client's browsing context. The answer depends on where the navigation ENDED — the URL after redirects,
  // and whether that is still same-origin — so this is a round trip: the request rides the outbox, the host performs the
  // navigation, and its reply settles the promise (swClientNavigateResult).
  navigate(client, url) {
    // "Parse url with this's associated service worker's script url as base"; a URL that doesn't parse rejects with
    // TypeError.
    const parsed = parseURL(url, realmURL() || null);
    if (parsed === null) return rejectedPromise(new TypeError('Failed to parse URL: ' + url));
    const target = parsed.href;
    // Only an HTTP(S) target or a `data:` one may be navigated to (the latter by a frame: the host's to say). That
    // refuses about:blank (a client may not be sent back to its initial document) and every non-fetchable scheme the
    // spec rejects the same way — file:///, view-source://, javascript:.
    if (!regExpTest(/^(?:https?|data):$/i, parsed.protocol)) return rejectedPromise(new TypeError('cannot navigate a client to ' + target));
    // Only a client THIS worker controls may be navigated: the registry's to say, as it is now — a `claim()` since the
    // object was made took it, another worker's took it away.
    const c = clientOf(client);
    if (!clientRecord(c.id)?.[4]) return rejectedPromise(new TypeError('the client is not controlled by this service worker'));
    const navId = ++navSeq;
    return new IntrinsicPromise((resolve, reject) => {
      pendingNavigations.set(navId, { resolve, reject, client });
      try { hostObject.swNavigateClient(c.id, target, navId); }
      catch (e) { pendingNavigations.delete(navId); reject(new TypeError(String(e && e.message || e))); }
    });
  }
});
function makeClient(id, url, type, frameType, focused) {
  const Ctor = (type == null || type === 'window') ? WindowClient : Client;
  return new Ctor(PLATFORM, id, url, type, frameType, focused);
}
// This worker's object of the client the registry's record `rec` (`[id, url, type, frame type, controlled, focused]`)
// is — the one it has for the id, brought to the record, unless the record's type calls for the other interface.
function clientObject(rec) {
  const id = rec[0], url = rec[1], type = rec[2], frameType = rec[3], focused = rec[5];
  let client = clientsById.get(String(id));
  const windowLike = type === 'window';
  if (!client || (client instanceof WindowClient) !== windowLike) {
    client = makeClient(id, url, type, frameType, focused);
    clientsById.set(String(id), client);
    return client;
  }
  objectAssign(clientOf(client), { url: url || '', type, frameType, focused: !!focused });
  return client;
}
// The registry's record of the client `id`, as this worker sees it, undefined for none — of another origin's, or of one
// gone (sw_objects.rs `swClient`).
const clientRecord = (id) => dom.swClient(String(id));
// The sender of a message, or the originator of a fetch, as a client — `event.source` / `clients.get(event.clientId)`
// are never missing: the registry's record where it has one, else one filled in here. Neither path carries a client
// TYPE, so the fill-in GUESSES `window`, which is what a client reached through a document's fetch or postMessage almost
// always is.
function clientFor(id, url) {
  const rec = clientRecord(id);
  if (rec) return clientObject(rec);
  // (…not one the registry once had: its object reflects a client gone)
  const client = makeClient(id, url, null, null, false);
  clientsById.set(String(id), client);
  return client;
}

// This worker's object of the client the registry's record `rec` of `id` is, undefined for none — the object of one gone
// let go of.
function clientOrNone(id, rec) {
  if (!rec) clientsById.delete(String(id));
  return rec ? clientObject(rec) : undefined;
}
// A DEADLOCK of this worker's: a navigation fetch event it has not answered whose handler waits on a `clients.get` of
// that navigation's own reserved client, while the worker can make no progress at all — no timer, nothing in flight (a
// fetch, a cache or IndexedDB request), and (the host's to say) no message waiting. Service Workers §4.4.1 lets that
// get go only as the client becomes execution ready, after the response the event withholds: a wait for good, as Chrome
// 156 has it (the document never made, measured 2026-11-02). The deliberate break, there and only once quiescent:
// Firefox 159's answer — the get resolved at once to the reserved client as a window client at about:blank, its id the
// reserved one, its frame type the navigable's ("nested" for a frame's), not focused, a message posted to it reaching
// the document once that commits (measured 2026-11-02) — the handler then going on to make its own response, its
// request sent once. A navigation whose response is still coming — a fetch's, a timer's, the cache's — is no deadlock,
// its get waiting on; an interval, repeating whether anything comes or not (one an earlier event of the worker left
// running), says nothing of that. Whether one was broken.
hostSteps.swBreakSelfWait = function () {
  const waited = dom.swSelfWaits();
  if (waited === undefined) return false;
  const count = listLength(waited);
  if (dom.timerOnceAwaited() || realmHooks.eventLoopActivity().async) return false;
  let broke = false;
  for (let i = 0; i < count; i++) {
    const rid = listAt(waited, i);
    const waiting = dom.swClientWaiters(rid);
    if (waiting === undefined) continue;
    const rec = clientRecord(rid);
    const client = rec ? clientObject([rec[0], 'about:blank', rec[2], rec[3], rec[4], false]) : undefined;
    for (let j = 0; j < waiting.length; j++) { const resolve = waiting[j]; resolve(client); }
    broke = true;
  }
  return broke;
};

// A reserved client execution ready, or discarded: each `clients.get` of it waiting resolved, to it or to none.
hostSteps.swClientSettled = function (id) {
  const key = String(id);
  const waiting = dom.swClientWaiters(key);
  if (waiting === undefined) return;
  const client = clientOrNone(key, clientRecord(key));
  for (let i = 0; i < waiting.length; i++) { const resolve = waiting[i]; resolve(client); }
};

// Clients (§4.4) — `self.clients` — made by the platform alone.
const Clients = defineClients({
  // (…one not execution ready yet — a navigation's reserved client, its document not committed — waited on until it is,
  // or until it is discarded, the navigation having made none: §4.4.1 "wait for either client's execution ready flag to
  // be set or for client's discarded flag to be set" — the host tells this worker as either happens:
  // `swClientSettled`)
  get(clients, id) {
    const rec = clientRecord(id);
    if (rec && rec[6] === false) return new IntrinsicPromise((resolve) => { dom.swClientWait(String(id), resolve); });
    return resolvedPromise(clientOrNone(id, rec));
  },
  // "Query Service Worker Client Objects", the registry's: the focused clients first, then the rest, each in CREATION
  // order. `options` is a ClientQueryOptions the bindings converted: `type` "window" by default, "all" keeping workers
  // too; `includeUncontrolled` false by default.
  matchAll(clients, options) {
    return resolvedPromise(objectFreeze(listMap(dom.swMatchClients(!!options.includeUncontrolled, options.type), clientObject)));
  },
  // A window is opened only on a user's activation — a notification click — which nothing here ever gives a service
  // worker: after its URL is checked (a TypeError where it parses as none, or is about:blank), an InvalidAccessError.
  openWindow(clients, url) {
    const parsed = parseURL(url, realmURL() || null);
    if (parsed === null) return rejectedPromise(new TypeError('Failed to parse URL: ' + url));
    if (parsed.href === 'about:blank') return rejectedPromise(new TypeError('Cannot open about:blank.'));
    return rejectedPromise(new DOMException('Not allowed to open a window.', 'InvalidAccessError'));
  },
  // Makes this active worker the controller of its in-scope clients: their fetches route through this SW. The host sets
  // each client's controller (the registry's) at the window's next step, and only then is the promise resolved (§4.3.4:
  // a task queued once every client's active service worker is set — `swClaimed`), so a `matchAll()` after it finds
  // them controlled. One that is no active worker yet — evaluating, installing, installed — claims none (an
  // InvalidStateError), as the registry says.
  claim() {
    if (!hostObject.swClaim()) {
      return rejectedPromise(new DOMException('Only the active worker can claim clients.', 'InvalidStateError'));
    }
    return new IntrinsicPromise((resolve) => { claimsPending.set(++claimsMade, resolve); });
  }
});

// ExtendableEvent (§4.5) — an `install` / `activate` event whose `waitUntil(promise)` extends the lifetime of its
// lifecycle step (and of the worker: the host waits for the promises before advancing it). Its lifetime — its pending
// promises, whether one rejected, whether it is active, which `waitUntil` checks — the engine's (extendable_events.rs), on
// a handle of its own; and the platform's wait for them, where one is under way (`whenExtensionsSettled`).
const ExtendableEvent = defineExtendableEvent(Event, {
  init(state) {
    state.lifetime = new dom.ExtendableEventStateBase();
    state.extensionsSettled = null;
  },
  waitUntil(state, promise) {
    dom.extWaitUntil(state.lifetime, state.isTrusted, state.dispatchFlag);
    settleLifetimePromise(state, promise);
  }
});
// "Add lifetime promise", the promise counted already: its settling told the engine a microtask after — the platform's
// wait over with the last of them to settle.
function settleLifetimePromise(state, promise) {
  const settled = (fulfilled) => () => promiseThen(resolvedPromise(), () => {
    const over = dom.extSettled(state.lifetime, fulfilled);
    if (over >= 0) state.extensionsSettled(over === 1);
  });
  promiseThen(promise, settled(true), settled(false));
}
// The platform's dispatch of an extendable event at the worker's global: active through its handlers and the microtask
// checkpoint after each (HTML's "clean up after running script", from a task: events.js `cleanUpAfterCallback` — a
// handler's microtasks, however deep they chain, may still `waitUntil` / `respondWith`), not from a later task.
const dispatchExtendable = (ev) => dispatchWithOnHandler(globalThis, ev);
// …and its wait for the event's lifetime promises once that is over — those added while others were pending too, the
// event being active while one is (§4.5.1) — `then(ok)`, `ok` whether every one fulfilled: as the last settles, or as a
// microtask where none is pending.
function whenExtensionsSettled(ev, then) {
  const state = eventState(ev);
  const over = dom.extAwait(state.lifetime);
  if (over < 0) state.extensionsSettled = then;
  else promiseThen(resolvedPromise(), () => then(over === 1));
}

// ExtendableMessageEvent (§4.6) — the `message` event a ServiceWorkerGlobalScope receives: the MessageEvent surface
// (data / origin / source / ports / lastEventId) on an EXTENDABLE event. A plain MessageEvent here made
// `event.waitUntil(...)` throw BEFORE the handler's reply was posted — the get-resultingClientId worker parks
// `event.waitUntil(testFinishPromise)` across a whole test, and its 'ok' reply never left (clients-get-resultingClientId
// TIMEOUT). waitUntil only extends the worker's lifetime — the message ACK stays dispatch-synchronous (run_worker),
// which matches "extended lifetime" semantics. Its `ports` a FrozenArray, the same object at every read.
const ExtendableMessageEvent = defineExtendableMessageEvent(ExtendableEvent);

// FetchEvent (§4.7) — dispatched for a controlled client's request. `respondWith(r)` supplies the Response (or a
// Promise of one); if no handler calls it, the request falls through to network. Its fields: what its init gave, the
// promise `respondWith` was given, and its `handled` promise — its flags and the outcome `handled` settles with the
// engine's (extendable_events.rs).
const FetchEvent = defineFetchEvent(ExtendableEvent, {
  init(state, init) {
    // Navigation Preload: the browser-issued preload Response when the controlling registration had preload
    // enabled, else undefined (the default). A SW serves it via `respondWith(event.preloadResponse)`.
    state.preloadResponse = init.preloadResponse ?? resolvedPromise(undefined);
    state.responsePromise = null;
    // `handled` — a promise that resolves once the event is handled with a valid response (or falls through to
    // network) and rejects with a "NetworkError" DOMException on a network-error outcome (uncalled+canceled, a rejected
    // respondWith, or a non-Response result): made at the first read (almost no SW reads it, so eager creation would
    // allocate a promise + closures per intercepted fetch for nothing), settled as the engine has the outcome.
    state.handledPromise = null;
    state.handledResolve = null;
    state.handledReject  = null;
  },
  get_handled(state) {
    if (!state.handledPromise) {
      state.handledPromise = new IntrinsicPromise((resolve, reject) => {
        state.handledResolve = resolve;
        state.handledReject  = reject;
      });
      // (…a SW that reads `handled` but ignores its rejection reports none unhandled)
      promiseThen(state.handledPromise, undefined, () => {});
      settleHandled(state);
    }
    return state.handledPromise;
  },
  // Valid only DURING dispatch — a script's, or the platform's (`dispatchExtendable`): after it finished, an
  // InvalidStateError — as is a second call (the engine's checks). The response is one of the event's lifetime promises,
  // and it sets the event's stop-propagation and stop-immediate-propagation flags, so no later `fetch` listener runs once
  // one has responded.
  respondWith(state, promise) {
    dom.fetchRespondWith(state.lifetime, state.dispatchFlag);
    settleLifetimePromise(state, promise);
    state.responsePromise = promise;
    state.propagationStopped = state.immediatePropagationStopped = true;
  }
});
// A fetch event's `handled` promise, where a read made it, settled as the engine has its outcome: none yet, resolved, or
// rejected.
function settleHandled(state) {
  if (state.handledPromise === null) return;
  const outcome = dom.fetchHandledState(state.lifetime);
  if (outcome === 1) state.handledResolve();
  else if (outcome === 0) state.handledReject(new DOMException('The fetch event resulted in a network error', 'NetworkError'));
}

// InstallEvent (§4.8) — the install event, whose `addRoutes(rules)` (the ServiceWorker Static Routing API) is its only
// member beyond ExtendableEvent's: the rules the bindings converted, verified and kept by the engine for this realm
// (sw_router.rs), their URL patterns against this script's URL, which Handle Fetch consults at the top of
// `swDispatchFetch`, where every controlled request already arrives. Validation is synchronous; the promise carries the
// outcome (the WPT worker awaits and records the rejection).
const InstallEvent = defineInstallEvent(ExtendableEvent, {
  addRoutes(state, rules) {
    dom.swAddRoutes(arrayIsArray(rules) ? rules : [rules], hostSteps.swHasFetchListener(), realmURL());
    return resolvedPromise(undefined);
  }
});

// Adjust a worker scope into a ServiceWorkerGlobalScope (run AFTER
// installWorkerScope, by run_worker for a service worker). A SW scope adds
// the real SW surface: lifecycle events (install/activate ExtendableEvents fired by
// the host after the script's initial run), the Clients API (clients.claim routes
// the controlled client's fetches here; client.postMessage crosses back to its
// navigator.serviceWorker), and FetchEvent dispatch with respondWith (see
// swDispatchFetch). It deliberately does NOT expose blob-URL minting —
// `URL` in a SW has no create/revokeObjectURL (cross-partition.https asserts
// `'revokeObjectURL' in URL` is false in a SW).
hostSteps.installServiceWorkerScope = function () {
  const drop = (o, k) => { try { delete o[k]; } catch (_) { try { o[k] = undefined; } catch (__) {} } };
  drop(globalThis.URL, 'createObjectURL');
  drop(globalThis.URL, 'revokeObjectURL');

  swScope.clients = new Clients(PLATFORM);
  // Host reply for a navigate(): `url` is where the client ended up, or '' when the result is
  // CROSS-ORIGIN (the spec resolves with null rather than handing back a client we may not see).
  // `error` non-empty means the navigation was refused — mixed content, a failed load — which is
  // a TypeError rejection.
  //
  // `clientId` is the context's id AFTER the navigation. It can differ from the one navigate() was
  // called on, because a navigation rebuilds the realm the id is derived from; resolving with the
  // stale object would hand back a client whose postMessage goes nowhere and whose focus() aims at
  // a discarded realm. The host has already registered the new id (the realm reports itself as it
  // loads, before the reply is queued), so prefer the registry's record.
  hostSteps.swClientNavigateResult = function (navId, url, clientId, error) {
    const pending = pendingNavigations.get(navId | 0);
    if (!pending) return;
    pendingNavigations.delete(navId | 0);
    if (error) return pending.reject(new TypeError(String(error)));
    if (!url) return pending.resolve(null);
    let client = pending.client;
    if (clientId && String(clientId) !== clientOf(client).id) {
      const rec = clientRecord(clientId);
      client = rec ? clientObject(rec) : makeClient(clientId, url, 'window', clientOf(client).frameType, false);
      clientsById.set(String(clientId), client);
    }
    clientOf(client).url = String(url);
    pending.resolve(client);
  };

  // A Soft Update of its registration, Handle Fetch's for a navigation, as the engine has it (service_worker.rs).
  hostSteps.swSoftUpdateLater = function () {
    const delay = dom.swSoftUpdateLater();
    if (delay < 0) return;
    realmHooks.setTimeout(() => {
      dom.swSoftUpdateDue();
      hostObject.swSoftUpdate();
    }, delay);
  };

  // Whether this SW has a `fetch` handler — an `addEventListener('fetch', …)` listener OR the
  // `onfetch` event-handler property (a bare `onfetch = fn`, which fires via fireWindowOnHandler at
  // dispatch but is NOT among its listeners). Snapshotted by the host after the script's initial run —
  // matching the spec, which records the fetch-handler presence at install time; a listener added
  // later is ignored (Chrome warns and does the same). Lets the client skip the cross-isolate
  // dispatch entirely for messaging/push-only service workers.
  hostSteps.swHasFetchListener = function () {
    const l = listenersOf(globalThis);
    return !!((l && l.fetch && l.fetch.length) || typeof globalThis.onfetch === 'function');
  };

  // What the worker's rules make of the request, `[SW_ROUTE_*, cache name, source]`, or null where it has none (→ the normal
  // fetch-event dispatch) — read off its request, not the getters a page may have replaced.
  const routerRoute = (req) => {
    if (req === null) return null;
    const s = requestOf(req);
    return dom.swFetchRoute(s.url, s.method, s.mode, s.destination);
  };
  // The requests this worker has not answered yet, by what asked (a fetch id is its realm's: `requestKey`), each the signal
  // its `event.request` follows — and the streams it answers with, each its reader till its last frame. A client's abort of
  // the fetch (host-routed: `swFetchAbort`) aborts the signal, with the reason it gave (Create Fetch Event and Dispatch), or
  // cancels the reader, firing the source stream's `cancel()` (readable-stream cancel/abort observability).
  const requestSignals = new InternalMap(), swStreamReaders = new InternalMap();
  const requestKey = (realmId, fetchId) => realmId + ':' + fetchId;
  hostSteps.swFetchAborted = hostTask(function (fetchId, realmId, wire) {
    const key = requestKey(realmId, fetchId);
    const signal = requestSignals.get(key), reader = swStreamReaders.get(key);
    const reason = decodeMessage(wire);
    if (signal !== undefined) {
      requestSignals.delete(key);
      signalAbort(signal, reason.failed ? new DOMException('The user aborted a request.', 'AbortError') : reason.data);
    } else if (reader !== undefined) {
      swStreamReaders.delete(key);
      try { reader.cancel(); } catch (_) {}
    }
  });

  // A navigation's preload response (`wire`: response_wire.rs `preload_response_wire`), the promise its fetch event has it
  // by: in once its server has taken its time (`slept`), beside the handler, its Resource Timing entry this worker's to
  // file then (Service Workers "Handle Fetch", its preload's "processResponseConsumeBody"; initiator type `navigation`).
  function preloaded(wire) {
    const startTime = realmHooks.performanceNow();
    const arrived = () => {
      realmHooks.recordResource({ name: wire.url, kind: J_PRELOAD, startTime, resp: wire.networkError ? undefined : wire });
      if (wire.networkError) throw new TypeError('Failed to fetch');
      return responseFromWire(wire);
    };
    const wait = wire.slept > 0 ? new IntrinsicPromise((resolve) => queueTask(() => resolve(undefined), wire.slept)) : resolvedPromise(undefined);
    return promiseThenChained(wait, arrived);
  }

  // Dispatch a `fetch` event for a controlled client's request (host-driven from run_worker).
  // Posts the respondWith Response back (or a fall-through / network-error marker) via the host —
  // `awaited` where a thread waits for it in place (a navigation's, a synchronous request's) — and `asked` when a
  // navigation's was offered (agent_clock.rs `navigationClock`), whose answer says when its event was dispatched, and when
  // its head and the whole of it came, on that clock (`t`, its wire's last member: sw_request.rs `sw_answer_times`).
  hostSteps.swDispatchFetch = function (reqJson, fetchId, realmId, awaited, asked) {
    let req, preloadResponse, preloadWire = null;
    let clientId = '', resultingClientId = '', replacesClientId = '', headFirst = false, requestClient = null;
    const key = requestKey(realmId, fetchId), signal = newAbortSignal();
    // (…its answer posted to the realm that asked — fetch ids are per-realm — with the time it spent on it, from when it
    // was due to take it — behind the events it was busy with first, a fetch event spinning 2 s on `Date.now()` 2 s:
    // timers.js `spentSince` — and from the event's dispatch, which a client waiting for it in place is on by:
    // sw-client.js)
    let dispatchedAt = 0, due = 0;
    let times = null;
    // (…and, its worker one of rules, how they routed it, as its timing tells: sw_router.rs `Routed`)
    let routed = null;
    const told = (json, by = json === FELL_THROUGH ? 'network' : 'fetch-event') =>
      routed === null ? json : stringSlice(json, 0, -1) + ',"routed":"' + routed[2] + ' ' + (routed[2] === '' ? '' : by) + '"}';
    const respond = (json, by) => {
      json = told(json, by);
      if (times !== null) {
        const now = windowTimeNow();
        json = stringSlice(json, 0, -1) + ',"t":[' + times[0] + ',' + (times[1] || now) + ',' + now + ']}';
      }
      try { hostObject.swFetchRespond(fetchId, json, realmId, spentSince(due), clockNow() - dispatchedAt); } catch (_) {}
    };
    try {
      const r = jsonParse(reqJson);
      dispatchedAt = clockNow();
      due = windowTimeHere();
      // The request's client's id (Create Fetch Event and Dispatch: whoever made it — a subresource's its fetching client
      // as it adopted it, sw_request.rs; a navigation's the document that began it, none for an address
      // bar's: service_worker_navigation_fetch; a worker's main script's its creator's), and its reserved client's: the
      // id minted for the document or the worker it will create, none for a subresource's.
      clientId          = r.clientId          || '';
      resultingClientId = r.resultingClientId || '';
      // (…a navigation's: the document it replaces, HTML "create navigation params by fetching")
      replacesClientId  = r.replacesClientId  || '';
      // (…the client the network judges it by, which a raced request's leg is fetched as: sw_request.rs `client`)
      requestClient     = r.client || null;
      // (…a `fetch()`'s, whose promise an opaque response's head settles: what any other request of no-cors has buffered)
      headFirst         = r.headFirst === true;
      preloadWire = r.preloadResponse || null;   // rebuilt into event.preloadResponse below
      const init = {method: r.method, headers: r.headers, signal};
      if (r.body_b64 && r.method !== 'GET' && r.method !== 'HEAD') init.body = bytesFromBase64(r.body_b64);
      req = new Request(r.url, init);
      const rs = requestOf(req);
      // The client's request as the wire carries it (request_state.rs `requestAdopt`): a NAVIGATION's mode 'navigate',
      // which the public Request constructor refuses — so the handler sees `event.request.mode === 'navigate'` — its
      // destination, reload / history flags, the navigating frame's origin, the redirect chain's latched
      // Sec-Fetch-Site seed / Origin taint and the intercepted hop's cookie verdict (a passthrough `fetch(event.request)`
      // reports them; a `new Request(event.request, init)` resets them to this worker's own) and the target frame's
      // ancestor-chain cookie verdict, and its default credentials 'include' (Fetch "create navigation request"); a
      // subresource's redirect / mode / credentials / cache / integrity / referrer, as a real browser hands its fetch
      // handler. The nav redirect mode 'manual' rides the wire (service_worker_navigation_fetch): a passthrough
      // `fetch(event.request)` of a redirecting URL yields an opaqueredirect, which the navigation consuming the
      // respondWith FOLLOWS (the private redirect_loc channel).
      rs.adopt(r);
      // Handle Fetch hands the SW a request whose header list is IMMUTABLE — an
      // `event.request.headers.append(...)` throws (request-end-to-end); a SW that wants
      // modified headers builds `new Request(event.request, {headers})`, whose copy gets
      // the mutable 'request' guard as usual.
      setHeadersGuard(rs.headers, 'immutable');
    } catch (_) { req = null; }
    // ── Static Routing API: the registered router rules are evaluated BEFORE any
    // fetch event exists (Handle Fetch's router evaluation precedes the event
    // dispatch — a 'network'-routed request must never run the fetch handler).
    routed = routerRoute(req);
    const route = routed ? routed[0] : 0;
    // A raced request (a GET's alone: the router's): the HOST runs the network leg RIGHT HERE (synchronously, on this
    // worker thread) and holds the result; the fetch event then dispatches as usual and the host decides the winner at
    // respondWith time by comparing the time its server took against the handler's measured dispatch span
    // (WorkerHost#race_winner — a network response of no ok status wins only where the handler answers nothing). Handle
    // Fetch's leg is "fetch given request": the request itself — its headers, its credentials mode, its mode, its
    // referrer, the navigation's initiator and cookie verdicts — as the engine describes it for the network
    // (fetch_request.rs), as a passthrough `fetch(event.request)` would be sent — its client the page's, not this realm.
    // (…the time it takes beside the handler's own, none of this worker's: `hostWait`)
    if (route === SW_ROUTE_RACE) {
      const rs = requestOf(req);
      const request = dom.fetchRequest(rs.state, headerListOf(rs.headers), null, 0, null)[1];
      try { hostWait(() => hostObject.swRaceNetwork(fetchId, realmId, request, requestClient), true); } catch (_) {}
    }
    // (…what it answers filtered, as main fetch has one not filtered: service_worker.rs `response_filter`)
    const filterOf = (resp) => {
      const a = responseOf(resp), q = requestOf(req);
      return dom.swResponseFilter(a.type, a.status, q.mode, q.url, documentOrigin(), q.destination);
    };
    // (…its wire, filtered in place: service_worker.rs `swFilterAnswer`)
    const filtered = (wire, filter) => {
      dom.swFilterAnswer(wire, filter);
      return wire;
    };
    const fallthrough = () => respond(FELL_THROUGH);
    if (route === SW_ROUTE_NETWORK) { fallthrough(); return; }
    if (route === SW_ROUTE_CACHE) {
      let resp;
      try { resp = routerCacheMatch(req, routed[1]); } catch (_) {}
      // Cache miss → the network (static-router-main-resource "fallback to the
      // network when there is no cache entry").
      if (!resp) { fallthrough(); return; }
      promiseThen(promiseThenChained(responseBytes(resp), bytes => respond(jsonStringify(filtered(serializeResponseWire(resp, bytes), filterOf(resp))), 'cache')), undefined, fallthrough);
      return;
    }
    // Navigation Preload: rebuild the browser-issued preload response (present only when preload was
    // enabled) as the `event.preloadResponse` the SW can `respondWith`, in once its server has taken its
    // time — a NETWORK response, its headers verbatim and immutable as a fetch's (the internal raw form),
    // not a script's checked through the Response constructor. A FAILED preload rejects it with a TypeError (Service Workers "Handle Fetch":
    // the preload response a network error); a disabled one leaves it the default undefined.
    if (preloadWire) preloadResponse = preloaded(preloadWire);
    const ev = new FetchEvent(PLATFORM, 'fetch', platformInit({
      request:           req,
      clientId:          clientId,
      resultingClientId: resultingClientId,
      replacesClientId:  replacesClientId,
      preloadResponse:   preloadResponse,
      cancelable:        true   // a FetchEvent is cancelable — preventDefault() (no respondWith) = network error
    }));
    // (…a navigation's reserved client, which a `clients.get` of its handler may wait on: `swBreakSelfWait`)
    const reserving = req !== null && requestOf(req).mode === 'navigate' && resultingClientId ? String(resultingClientId) : null;
    if (reserving) dom.swReserving(reserving);
    requestSignals.set(key, signal);
    if (asked !== undefined && asked !== null) times = [dom.navigationDispatched(asked), 0];
    dispatchExtendable(ev);
    // The event handled `ok` or not — `handled` resolved, or rejected with a "NetworkError" DOMException (Create Fetch
    // Event and Dispatch) — and its request answered, where it is not yet: with the `wire` result, or by the frames of a
    // streamed response (null) — whatever comes of it after, the client has its answer. The engine keeps each to once
    // (`fetchHandled`); whether the request is now answered.
    const state = eventState(ev);
    const handled = (ok) => {
      if (dom.fetchHandled(state.lifetime, ok, false) & HANDLED_SETTLE) settleHandled(state);
    };
    const answer = (ok, wire) => {
      const done = dom.fetchHandled(state.lifetime, ok, true);
      if (done & HANDLED_SETTLE) settleHandled(state);
      if (!(done & HANDLED_ANSWER)) return false;
      requestSignals.delete(key);
      if (reserving) dom.swReservingOver(reserving);
      if (wire !== null) respond(wire);
      return true;
    };
    const networkError = () => answer(false, jsonStringify({networkError: true}));
    const dispatched = dom.fetchDispatched(state.lifetime, state.canceled);
    if (dispatched === SW_OUTCOME_NETWORK_ERROR) { networkError(); return; }
    if (dispatched === SW_OUTCOME_NETWORK) { answer(true, FELL_THROUGH); return; }
    // A respondWith Response delivered INCREMENTALLY —
    // a `start` frame (head) then a `chunk` frame per enqueued piece then `close`/`error` — so the
    // client observes bytes as they are produced (a body the SW keeps open, a stream errored mid-
    // flight).
    const streamDeliver = resp => {
      let reader;
      // Claim the reader BEFORE committing: a locked/disturbed body can't be streamed → network error.
      try { reader = responseOf(resp).bodyStream.getReader(); } catch (_) { networkError(); return; }
      // (…handled the moment its head is delivered, the request answered by its frames)
      if (!answer(true, null)) return;
      swStreamReaders.set(key, reader);
      const emit = (kind, payload) => {
        try { hostObject.swFetchStream(fetchId, kind, payload || '', realmId, spentSince(due), clockNow() - dispatchedAt); } catch (_) {}
      };
      emit('start', told(jsonStringify(filtered(serializeResponseMeta(resp), filterOf(resp)))));
      const pump = () => promiseThenChained(reader.read(), ({ value, done }) => {
        if (done) { swStreamReaders.delete(key); emit('close'); return; }
        // Each chunk must be a BufferSource; any other value errors the response body stream
        // (respond-with-response-body-with-invalid-chunk).
        let bytes;
        if (value instanceof Uint8Array)               bytes = value;
        else if (value instanceof ArrayBuffer)         bytes = new Uint8Array(value);
        else if (arrayBufferIsView(value) && viewBuffer(value) instanceof ArrayBuffer) bytes = bytesOfView(value);
        else { swStreamReaders.delete(key); emit('error'); try { reader.cancel(); } catch (_) {} return; }
        emit('chunk', bytes);
        return pump();
      });
      // (…a read that failed, or anything that threw after the head went out: the body errored — the request is
      // answered, so no network error can stand in for it)
      return promiseThen(pump(), undefined, () => { swStreamReaders.delete(key); emit('error'); });
    };
    // `handled` resolves only once the body has been materialized to the wire, so a late serialization failure still
    // rejects it consistently with the client fetch: nothing leaves the client fetch pending but a promise that never
    // settles, which the request waits on as Handle Fetch does.
    promiseThen(promiseThenChained(state.responsePromise, resp => {
        const s = responseOf(resp);
        // (…one an opaque filter hides the body of buffered for what renders the bytes that ride apart, as it is answered)
        const filter = s === undefined ? '' : filterOf(resp);
        const streams = s !== undefined && s.bodyIsStream && (filter !== 'opaque' || headFirst);
        if (times !== null) times[1] = windowTimeNow();
        const outcome = dom.fetchFulfilled(s && s.type, streams, awaited, realmId | 0);
        if (outcome === SW_OUTCOME_NETWORK_ERROR) { networkError(); return; }
        if (outcome === SW_OUTCOME_STREAMED) return streamDeliver(resp);
        // (…a stream's handled as its head is, as streamed delivery has it, whatever then becomes of its body: Chrome and
        // Firefox, a navigation's stream that errors or never closes)
        if (s.bodyIsStream) handled(true);
        return promiseThenChained(responseBytes(resp), bytes => answer(true, jsonStringify(filtered(serializeResponseWire(resp, bytes), filter))));
      }), undefined, networkError);
  };
  // A `postMessage` to this SW arrives here (host-driven from run_worker): its `source` the posting Client, so the SW's
  // handler (and the WPT ServiceWorkerTestEnvironment) can reply via `event.source` — or, from a service worker (`sender`
  // its handle: this one's own, another version's), that ServiceWorker — its origin the sender's (from its URL).
  hostSteps.swClientMessage = function (dataStr, clientId, clientURL, sender) {
    const origin = (clientURL && parseURL(clientURL)?.origin) || '';
    awaitingRead(dataStr);
    atItsTime('c' + clientId, sentAt(dataStr), () => {
      const source = sender ? realmHooks.serviceWorkerObjects.worker(sender) : clientFor(clientId == null ? 'client' : clientId, clientURL);
      deliverMessage(decodeMessage(dataStr), source, origin);
    });
  };
  // The worker itself and its registration (sw-client.js): what it was spawned with, the engine's (service_worker.rs
  // `swGlobal`) — its registration's number and scope, threaded from its job through worker_spawn, and its updateViaCache
  // mode.
  const global = dom.swGlobal(), scope = global[0], uvc = global[1], id = global[2];
  const { serviceWorker, registration } = realmHooks.serviceWorkerObjects.own(dom.workerHandle(), id, scope, uvc);
  swScope.serviceWorker = serviceWorker;
  swScope.registration = registration;
};

// Fire the service worker's lifecycle events (host-driven from run_worker, each as the host's step reaches it, its state
// and its registration's told it before). The event's OUTCOME — every `waitUntil` promise settled, and whether any
// rejected — is what gates the registration's lifecycle ("Install" fails the version on a rejected waitUntil; "Activate"
// completes regardless but the state stays 'activating' until then): told the host as it comes (`swEventSettled`, the
// engine's marker: sw_registry.rs `Own`), not awaited inline — a waitUntil parked on a client message can only settle
// if this worker keeps reading its inbox while the event is pending.
hostSteps.swFireLifecycleEvent = function (type) {
  // The install event is an InstallEvent (addRoutes — the Static Routing API); activate a plain ExtendableEvent.
  const ev = new (type === 'install' ? InstallEvent : ExtendableEvent)(PLATFORM, type, platformInit({}));
  dispatchExtendable(ev);
  if (type === 'activate') hostSteps.swSkipWaited();
  // A rejected waitUntil must not short-circuit the wait — the state transition happens only after EVERY lifetime promise
  // settled (extendable-event-waituntil "reject precedence"), those added while others were pending too.
  whenExtensionsSettled(ev, (ok) => {
    if (type === 'install') dom.swInstalled();
    hostObject.swEventSettled(ok);
  });
};

// HTML "report an exception" in a worker: an ErrorEvent of its message and place at the worker's global first
// (platform-globals reportException) — then, unless a listener canceled that, in a DEDICATED worker one of the same at
// its Worker (`workerReportError`), whatever threw it: its script, a listener, a timer. A SHARED worker's is logged where
// it is, and what its script threw as it was run goes to its SharedWorkers too, which HTML does not say: Chrome 159 and
// Firefox 162 alike, which part on what a listener or a timer of it throws.
realmHooks.forwardUnhandledError = function (ev) {
  if (workerKind !== 'dedicated' && !(workerKind === 'shared' && reportingScript)) return false;
  const { message, filename, lineno, colno } = eventState(ev);
  hostObject.workerReportError(message, filename, lineno, colno);
  return workerKind === 'dedicated';
};
// …whether what is being reported is what the worker's own script threw.
let reportingScript = false;
function reportOfScript(report) {
  reportingScript = true;
  try { report(); } finally { reportingScript = false; }
}
// The worker's script run, named its URL, an exception it throws the worker's to report — and the worker runs on: whether it
// is a script at all, one that does not parse failing the worker (HTML "run a worker": its error to rethrow set).
hostSteps.runWorkerScript = function (url, src) {
  try {
    dom.runClassicScript(url, src, 0);
  } catch (e) {
    if (!dom.classicScriptParses(src)) {
      logUncaught(e, `${e} at ${url}`);
      return false;
    }
    reportOfScript(() => realmHooks.reportScriptError(e, url));
  }
  return true;
};
// …a module worker's, as its evaluation throws.
hostSteps.reportWorkerModuleError = (e) => reportOfScript(() => realmHooks.reportError(e));
const UNCAUGHT = 'Uncaught ';
// …and an exception a worker this global made reported up to it, which its thread hands over as its message and place:
// the events' `error` is null. Uncanceled, it goes on up from a dedicated worker, and is logged where it ends — the page's, a shared worker's — as
// any exception nothing canceled is (`realmHooks.reportException`).
hostSteps.reportWorkerScriptError = function (message, filename, lineno, colno) {
  const ev = new ErrorEvent('error', { __proto__: null, message, filename, lineno, colno, error: null, cancelable: true });
  if (!dispatchWithOnHandler(globalThis, ev)) return;
  if (!realmHooks.forwardUnhandledError(ev)) logUncaught(stringStartsWith(message, UNCAUGHT) ? stringSlice(message, UNCAUGHT.length) : message, `${message} at ${filename}:${lineno}`);
};

// Called by the Ruby worker loop with each main → worker message (a JSON string): a `message` event at the worker's
// global scope, so both `self.onmessage = …` and `self.addEventListener('message', …)` pick it up. A shared worker's
// every message is a connection — the inside port of a SharedWorker's channel — which its `connect` event carries, the
// port its source as well (HTML "run a worker").
// (…held while a module worker's script graph is still coming in — its port message queue enabled once its script has
// run, HTML "run a worker" — and delivered then, in order: `beginModuleWorker`)
let heldOwnerMessages = null;
hostSteps.workerOnMessage = function (dataStr) {
  if (heldOwnerMessages !== null) {
    listPush(heldOwnerMessages, dataStr);
    return;
  }
  awaitingRead(dataStr);
  atItsTime('o', sentAt(dataStr), () => onOwnerMessage(dataStr));
};
// A module worker's script graph (HTML "fetch a module worker script graph", module_map.rs), from `url`: its modules
// landing as far after their fetches began as their servers took, the worker's timers waiting each out on the clock it
// follows, its window's — then run (WorkerRuntime#begin_module_graph's `moduleWorkerRun`), and the messages its owner
// posted meanwhile delivered.
hostSteps.beginModuleWorker = function (url) {
  const gid = dom.moduleGraphBegin(String(url), subresourceHost);
  heldOwnerMessages = newList();
  const land = () => {
    const due = gid ? dom.moduleGraphDue(gid) : 0;
    if (due > 0) {
      realmHooks.setTimeout(land, due);
      return;
    }
    try {
      hostObject.moduleWorkerRun(gid ? dom.moduleGraphResult(gid) : null);
    } finally {
      const held = heldOwnerMessages;
      heldOwnerMessages = null;
      listEach(held, (dataStr) => hostSteps.workerOnMessage(dataStr));
    }
  };
  land();
};
function onOwnerMessage(dataStr) {
  const m = decodeMessage(dataStr);
  if (workerKind === 'shared') {
    if (!m.failed) dispatchWithOnHandler(globalThis, createMessageEvent('connect', { data: '', origin: '', source: m.ports[0], ports: m.ports }));
  } else {
    dispatchWithOnHandler(globalThis, createMessageEvent(messageEventType(m), { data: m.data, ports: m.ports }));
  }
}
