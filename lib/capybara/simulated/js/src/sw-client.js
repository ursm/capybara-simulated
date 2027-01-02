// The Service Worker objects, generated from their IDL: what a page script observes for a registered service worker —
// `navigator.serviceWorker` (ServiceWorkerContainer), the ServiceWorkerRegistration, and its ServiceWorker objects
// (installing / waiting / active) with their lifecycle `state` + `statechange` / `updatefound` events — and the service
// worker's own view of itself and its registration (`self.serviceWorker`, `self.registration`), the same interfaces'.
//
// The service worker ITSELF runs as a separate-isolate executor worker
// (`worker_spawn(service: true)` → its own V8 isolate + Ruby thread). Every global's objects
// — a window's, a frame's, a worker's, the service worker's own — are views of the host's
// registry (sw_registry.rs): the host steps each version's lifecycle (installing → installed
// → activating → activated — browser.rb sw_step), a task apart so a listener attached in the
// register-promise `.then` chain observes each transition, and every global's objects take
// each step as its events (Update Worker State). The SW's own `install` / `activate` handlers
// run in the worker isolate (see `installServiceWorkerScope`), each as the host's step
// reaches it.

import { EventTarget, Event, createMessageEvent, dispatchWithOnHandler, installEventHandlerAttrs, installMessageQueueHandlers } from './events.js';
import { decodeMessage, encodeMessage, meetServiceWorker, messageEventType, sentAt } from './workers.js';
import { askedWorker, atItsTime, clockAtLeast, clockNow, followWindowClock, hostTask, hostWait, queueTask } from './timers.js';
import { requestBodyBase64 } from './request-body.js';
import { rawFromWire } from './response-wire.js';
import { realmURL } from './document-origin.js';
import { parseURL } from './url-parse.js';
import {
  defineNavigationPreloadManager,
  defineServiceWorker,
  defineServiceWorkerContainer,
  defineServiceWorkerRegistration
} from './generated/bindings.js';
import {
  IntrinsicPromise,
  promiseThen,
  PLATFORM,
  jsonParse,
  pendingPromise,
  rejectedPromise,
  resolvedPromise,
  slotsOf
} from './webidl.js';
import { NO_MEMBERS, ReadableStream, streamAborts } from './streams.js';
import { DOMException } from './dom-exception.js';
import { responseHeader } from './header-rules.js';
import { FETCH_CONTROLLED, ROUTE_SERVICE_WORKER } from './constants.js';
import { dom, hostObject, hostSteps, listMap, listPush, newList, realmHooks } from './engine.js';
import {
  InternalMap, mathCeil, numberIsFinite, objectFreeze, reflectApply, typedArraySet, viewByteLength
} from './intrinsics.js';
import { trustedScriptURL } from './trusted-types.js';

// This browsing context's id as a service-worker client (the source of client→SW
// messages, and the routing key for SW→client replies): its document's environment id —
// the reserved client id its navigation's chain minted, which the realm ADOPTED (the host's
// telling, realm_identity.rs `realmClientId`: create_frame_realm, Browser#boot_response_into_ctx),
// a new one for each document of the page though its realm is reused — so its reply is
// delivered back to THAT document's navigator.serviceWorker (Browser#deliver_worker_messages
// routes by this id), clients.matchAll() tells frames apart, and `event.resultingClientId` ===
// clients.get(...).id === the id this context messages the SW as. A realm built outside a chain
// has the host's id of it (worker_host.rs `client_id`, which mints every client id).
export function clientId() {
  return dom.realmClientId() ?? hostObject.clientId(realmHooks.realmId());
}

// NavigationPreloadManager (Service Workers §3.5) — `registration.navigationPreload` — generated from its IDL, made by
// the platform alone, its slot the registration it is of. The enabled flag and header value are the registration's, the
// registry's (sw_registry.rs `Settings`: a client and the service worker's isolate read one state, and a navigation). A
// registration with no active worker has none to set: enable / disable / setHeaderValue then reject with an
// InvalidStateError (getState still answers, one unregistered since its own all the same).
const preloadOf = (o) => slotsOf(o, 'NavigationPreloadManager');
function setPreload(manager, enabled, header) {
  const reg = preloadOf(manager).registration;
  if (!versionsOf(reg).active) return rejectedPromise(new DOMException('There is no active worker for navigation preload.', 'InvalidStateError'));
  dom.swSetNavigationPreload(registrationOf(reg).id, enabled, header);
  return resolvedPromise(undefined);
}
const NavigationPreloadManager = defineNavigationPreloadManager({
  init(slots, registration) { slots.registration = registration; },
  enable: (manager) => setPreload(manager, true, null),
  disable: (manager) => setPreload(manager, false, null),
  // (…a ByteString, which the bindings converted, that is a header value: no NUL, CR or LF, and no leading or trailing
  // tab or space — Fetch's "header value")
  setHeaderValue(manager, value) {
    if (!dom.headerValue(value)) {
      return rejectedPromise(new TypeError("Failed to execute 'setHeaderValue' on 'NavigationPreloadManager': The string contains invalid characters."));
    }
    return setPreload(manager, null, value);
  },
  getState(manager) {
    const settings = settingsOf(preloadOf(manager).registration);
    return resolvedPromise({ enabled: !!settings?.[1], headerValue: settings?.[2] ?? 'true' });
  }
});

// This realm's objects of the session's registrations and service workers — one of each per realm (Service Workers "get
// the service worker registration object" / "get the service worker object"), made as a client first meets it:
// registration number → ServiceWorkerRegistration, worker handle → ServiceWorker. What they reflect — a registration's
// versions, a worker's state — is the host's registry (sw_registry.rs), which every realm reads alike; what changes it
// reaches every realm's objects as their events (`swWorkerStateChanged`, `swRegistrationUpdateFound`).
const registrationObjects = new InternalMap();
const workerByHandle      = new InternalMap();

// ServiceWorker (Service Workers §3.1), generated from its IDL — made by the platform alone: a client's reflection of a
// worker (a registration's version, a controller, the service worker a global is). Its slots: its script URL and state,
// and the handle of the worker it reflects.
const workerOf = (o) => slotsOf(o, 'ServiceWorker');
// This realm's of the worker `handle`, which follows the window's clock (its worker's timers run on it), made where it
// has none — its script URL and state the registry's (`scriptURL`, and `redundant`, for a worker the registry has let go).
// (…made in `state` where the host says what it was as this realm was told of it, else the registry's now)
function workerObject(handle, scriptURL = '', state = undefined) {
  const h = handle | 0;
  let worker = workerByHandle.get(h);
  if (!worker) {
    const rec = dom.swWorker(h);
    followWindowClock();
    meetServiceWorker();
    worker = new ServiceWorker(PLATFORM, rec?.[0] ?? scriptURL, String(state ?? rec?.[1] ?? 'redundant'), h);
    workerByHandle.set(h, worker);
  }
  return worker;
}
// A worker's state moved: `statechange` fired where it is a change.
function setWorkerState(worker, state) {
  const w = workerOf(worker);
  if (w.state === state) return;
  w.state = state;
  dispatchWithOnHandler(worker, new Event('statechange'));
}
// SW postMessage: serialized and routed to the SW's `message` event (source = this client, or the service worker this
// global is — itself among them, or another version of its registration). The SW replies via `event.source.postMessage`,
// delivered to this container's 'message' event (see swDeliverClientMessage). An uncloneable message, or a bad
// transfer list, is the caller's DataCloneError.
// (…an InvalidStateError of a document no longer fully active, Chrome 159 and Firefox 162, where the text delivers it all
// the same)
function postToWorker(worker, message, transfer) {
  if (!dom.documentFullyActive()) throw new DOMException("Failed to execute 'postMessage' on 'ServiceWorker': The document is no longer active.", 'InvalidStateError');
  const payload = encodeMessage(message, transfer);
  const href = realmURL();
  const sender = ownWorker ? workerOf(ownWorker).handle : 0;
  try { hostObject.serviceWorkerPostMessage(workerOf(worker).handle, payload, clientId(), href, sender); } catch (_) {}
  askedWorker();
}
const ServiceWorker = defineServiceWorker(EventTarget, {
  init(slots, scriptURL, state, handle) {
    slots.scriptURL = scriptURL;
    slots.state = state;
    slots.handle = handle;
  },
  postMessage_message_transfer: (worker, message, transfer) => postToWorker(worker, message, transfer),
  postMessage_message_options: (worker, message, options) => postToWorker(worker, message, options.transfer),
  installEventHandlers: installEventHandlerAttrs
});

// ServiceWorkerRegistration (Service Workers §3.2), generated from its IDL — made by the platform alone, one per
// registration in a realm (`registrationObjects`), the service worker's own (`self.registration`) among them. Its slots:
// its scope, its number in the registry, its versions as it last read them from there, the updateViaCache mode it has
// until the registry holds one (the job's whose worker this realm is: a job commits its mode once that evaluated), and
// its NavigationPreloadManager ([SameObject], made at the first read).
const registrationOf = (o) => slotsOf(o, 'ServiceWorkerRegistration');
// A registration's versions, `{installing, waiting, active}` (each a ServiceWorker or null), as this realm was told them:
// Service Workers "Update Registration State" sets each environment's object's attribute in a task queued on its event
// loop, so a realm sees them change in the order of the host's steps — a job's promise resolved (`swJobSettled`) before
// the next version's install moved it on — not as the registry stands when its thread gets to read it. Its object made,
// they are the registry's as they are then ("get the service worker registration object").
function versionsOf(reg) {
  const r = registrationOf(reg);
  return { installing: r.installing, waiting: r.waiting, active: r.active };
}
// …`handles` `[installing, waiting, active, and each one's state]` (0 / null for none) set on its object.
function setVersions(reg, handles) {
  const r = registrationOf(reg);
  const at = (i) => (handles[i] ? workerObject(handles[i], '', handles[i + 3]) : null);
  r.installing = at(0);
  r.waiting    = at(1);
  r.active     = at(2);
}
// Update Registration State reached this realm: its object of the registration `id`, where it has one, takes them.
hostSteps.swRegistrationVersions = function (id, installing, waiting, active, installingState, waitingState, activeState) {
  const reg = registrationObjects.get(id | 0);
  if (reg) setVersions(reg, [installing, waiting, active, installingState, waitingState, activeState]);
};
// What the registry holds of it, live or unregistered: `[updateViaCache mode, preload enabled, preload header value]`.
const settingsOf = (reg) => dom.swRegistrationSettings(registrationOf(reg).id);
const ServiceWorkerRegistration = defineServiceWorkerRegistration(EventTarget, {
  init(slots, scope, id) {
    slots.scope = scope;
    slots.id = id;
    slots.installing = null;
    slots.waiting = null;
    slots.active = null;
    slots.jobUpdateViaCache = 'imports';
    slots.navigationPreload = null;
  },
  get_installing: (reg) => versionsOf(reg).installing,
  get_waiting: (reg) => versionsOf(reg).waiting,
  get_active: (reg) => versionsOf(reg).active,
  get_updateViaCache: (reg) => settingsOf(reg)?.[0] ?? registrationOf(reg).jobUpdateViaCache,
  get_navigationPreload: (reg) => (registrationOf(reg).navigationPreload ??= new NavigationPreloadManager(PLATFORM, reg)),
  update: (reg) => scheduleJob('update', '', registrationOf(reg).scope, null, '', registrationOf(reg).id),
  // (…the Unregister job at its scope, resolving with whether the map held a registration there — false once it is
  // already gone: "Unregister twice")
  unregister: (reg) => scheduleJob('unregister', '', registrationOf(reg).scope, null, '', registrationOf(reg).id),
  installEventHandlers: installEventHandlerAttrs
});

// This realm's object of the registration `id` at `scope`, made where it has none — and of the one `url` matches in the
// registration map as this environment's storage key has it (sw_objects.rs).
// (…made with `versions` `[installing, waiting, active]` where the host says what they were as it was told of it, else
// the registry's now)
function registrationObject(id, scope, versions) {
  let reg = registrationObjects.get(id);
  if (!reg) {
    reg = new ServiceWorkerRegistration(PLATFORM, scope, id);
    registrationObjects.set(id, reg);
    setVersions(reg, versions ?? dom.swVersions(id));
  }
  return reg;
}
function registrationForURL(url) {
  const entry = dom.swMatchRegistration(url);
  return entry ? registrationObject(entry[0], entry[1]) : null;
}

// ServiceWorkerContainer (Service Workers §3.4) — `navigator.serviceWorker` — generated from its IDL, made by the
// platform alone. Its controller its client's, the registry's (sw_registry.rs `swController`: no slot of its own). Its
// slots: its `ready` promise — CACHED (`sw.ready === sw.ready`), resolved with the active registration matching its
// client's creation URL (`activeRegistrationForClient` — not merely "some active registration"); resolving is
// idempotent, so a read after activation returns the settled promise — and the steps of its realm (`CONTAINER_STEPS`),
// whose registrations it answers with whichever realm's members a page calls.
const containerOf = (o) => slotsOf(o, 'ServiceWorkerContainer');
// The container's `ready` resolved, where a registration of its client's creation URL is active now.
function maybeResolveReady(container = serviceWorkerContainer) {
  const c = containerOf(container);
  if (!c.resolveReady) return;
  const reg = activeRegistrationForClient();
  if (reg) c.resolveReady(reg);
}
const CONTAINER_STEPS = {
  maybeResolveReady,
  // (…the service worker object of its client's active service worker, null for none: §3.4.1)
  controller() {
    const h = dom.swController(false);
    return h ? workerObject(h) : null;
  },
  register: (scriptURL, options) => register(trustedScriptURL(null, scriptURL, 'ServiceWorkerContainer register'), options),
  getRegistration(clientURL) {
    const url = dom.swClientURL(clientURL);
    return resolvedInTask(() => registrationForURL(url) || undefined);
  },
  // (…a FrozenArray)
  getRegistrations() {
    return resolvedInTask(() => objectFreeze(listMap(dom.swRegistrations(), (entry) => registrationObject(entry[0], entry[1]))));
  }
};
// A promise the registry's answer resolves — looked up "in parallel" and resolved by a task queued on this realm's event
// loop (Service Workers `getRegistration()` / `getRegistrations()`), so a state the host is telling every realm of in the
// meantime — a worker activated: each realm's `statechange` — has reached them all first.
const resolvedInTask = (answer) => new IntrinsicPromise((resolve) => { queueTask(() => resolve(answer())); });
const ServiceWorkerContainer = defineServiceWorkerContainer(EventTarget, {
  init(slots) {
    slots.ready = null;
    slots.resolveReady = null;
    slots.steps = CONTAINER_STEPS;
    // (…and its client message queue: the messages its service workers posted it, held while it is disabled)
    slots.queued = newList();
    slots.queueEnabled = false;
  },
  get_controller: (container) => containerOf(container).steps.controller(),
  get_ready(container) {
    const c = containerOf(container);
    c.ready ??= new IntrinsicPromise(resolve => { c.resolveReady = resolve; });
    c.steps.maybeResolveReady(container);
    return c.ready;
  },
  register: (container, scriptURL, options) => containerOf(container).steps.register(scriptURL, options),
  getRegistration: (container, clientURL) => containerOf(container).steps.getRegistration(clientURL),
  getRegistrations: (container) => containerOf(container).steps.getRegistrations(),
  startMessages: (container) => enableClientMessageQueue(container),
  // (…as an `onmessage` set does, §3.4.7)
  installEventHandlers: installMessageQueueHandlers(enableClientMessageQueue)
});
// The container's client message queue enabled (Service Workers §3.4: by `startMessages()`, an `onmessage` set, and HTML
// "the end" once DOMContentLoaded fired — a worker client's from the start): what it held delivered, each a task of its
// own, in order. Once.
export function enableClientMessageQueue(container = serviceWorkerContainer) {
  const c = containerOf(container);
  if (c.queueEnabled) return;
  c.queueEnabled = true;
  const queued = c.queued;
  c.queued = newList();
  for (let i = 0; i < queued.length; i++) queueTask(() => deliverClientMessage(queued[i]));
}

// ServiceWorkerContainer's register(scriptURL, options), its arguments converted (`options` a RegistrationOptions), and a
// registration's update() and unregister(): a Register, Update or Unregister job (sw_objects.rs `swJob` — Start Register's
// checks) the host runs at the scope (browser.rb sw_schedule_job — the scope's job queue, the script's fetch and its
// worker's evaluation), the promise its settlement resolves: with this realm's object of the registration, or — unregister()'s —
// with whether there was one. Asked from any global: a worker's jobs are the same jobs, their settlement told it too.
const register = (scriptURL, options) =>
  scheduleJob('register', scriptURL, options.scope === undefined ? null : options.scope, options.updateViaCache, options.type, 0);
// (…job number → the resolve / reject of each promise waiting on it: an equivalent job joins the one before it)
const pendingJobs = new InternalMap();
// (…none scheduled by a document no longer fully active, its promise never settled: Resolve Job Promise and Reject Job
// Promise settle it by a task queued on the job's client's event loop, which runs that document's tasks no more —
// Chrome's and Firefox's, measured — and the host that would schedule the job went with the document)
function scheduleJob(kind, scriptURL, scope, updateViaCache, type, registrationId) {
  const job = dom.swJob(kind, scriptURL, scope, updateViaCache, type, registrationId);
  if (!dom.documentFullyActive()) return pendingPromise();
  const id = hostObject.swScheduleJob(job);
  // (…update() step 2 and 4)
  if (!id) throw new DOMException('Failed to update a ServiceWorker: the registration has no worker, or the worker asking is installing.', 'InvalidStateError');
  return new IntrinsicPromise((resolve, reject) => {
    const waiting = pendingJobs.get(id) || newList();
    listPush(waiting, { kind, resolve, reject });
    pendingJobs.set(id, waiting);
  });
}
const jobError = (name, message) => (name === 'TypeError' ? new TypeError(message) : new DOMException(message, name));
// The host queues a job's run as a task of the platform's, and tells every realm how it settled: rejected with an error
// of `errorName`, or resolved with the registration `registrationId` at `scope` — an Unregister job with whether it
// `unregistered` one.
hostSteps.swQueueJob = function (id) {
  queueTask(() => hostObject.swRunJob(id));
};
// (…`installing`, `waitingVersion`, `active` the registration's versions as the host's step that settled it left them, which its
// object, made here, starts from)
hostSteps.swJobSettled = function (id, registrationId, scope, errorName, message, unregistered, installing, waitingVersion, active, ...states) {
  const waiting = pendingJobs.get(id | 0);
  if (!waiting) return;
  pendingJobs.delete(id | 0);
  if (errorName) {
    const error = jobError(String(errorName), String(message));
    for (let i = 0; i < waiting.length; i++) { const w = waiting[i]; w.reject(error); }
    return;
  }
  for (let i = 0; i < waiting.length; i++) {
    const w = waiting[i];
    if (w.kind === 'unregister') {
      w.resolve(!!unregistered);
      continue;
    }
    w.resolve(registrationObject(registrationId | 0, String(scope), installing === undefined ? undefined : [installing, waitingVersion, active, states[0], states[1], states[2]]));
  }
};

// The host's next lifecycle step for the worker `handle`, queued as a task of the platform's — each step one, so an
// observer sees every state between (sw_registry.rs `queue_step`).
hostSteps.swQueueStep = function (handle) {
  queueTask(() => {
    hostObject.swStep(handle);
    // (…which may have the worker fire its install or activate event: at this time, its step ending here)
    askedWorker();
  });
};

// …and the evaluation of the worker `handle` its job waits on (`ok`, or failed with `message`), taken `ms` later: a module
// worker's graph whose servers took that long (browser.rb `run_sw_job_events`).
hostSteps.swJobEvaluatedAfter = function (handle, ok, message, ms) {
  queueTask(() => hostObject.swJobEvaluated(handle, ok, message), ms);
};

// What the service workers' host tells its own window's realms as it takes a step (`fn` the host step, `args` its
// arguments), told this one, another window's: a task of this event loop (browser.rb `sw_tell_realms`).
hostSteps.swToldLater = function (fn, ...args) {
  queueTask(() => reflectApply(hostSteps[fn], undefined, args));
};

// Update Worker State reached this realm: its ServiceWorker of the worker, where it has one, takes the state — its
// `statechange` fired — and a worker activated may make this client's `ready`.
// A redundant worker is done with: its object goes — no version or controller can hold it again.
hostSteps.swWorkerStateChanged = function (handle, state) {
  const h = handle | 0;
  const worker = workerByHandle.get(h);
  if (worker) setWorkerState(worker, String(state));
  if (state === 'activated') maybeResolveReady();
  if (state === 'redundant') workerByHandle.delete(h);
};
// …and a worker began installing the registration `id`: this realm's object of it, where it has one, fires
// `updatefound`.
hostSteps.swRegistrationUpdateFound = function (id) {
  const reg = registrationObjects.get(id | 0);
  if (reg) dispatchWithOnHandler(reg, new Event('updatefound'));
};
// The registration this client's `ready` resolves with: the one matching its CREATION URL (Service Workers §3.4.4 — the
// URL its document was made at, which history.pushState leaves), where it has an active worker. None of a context that
// is no client.
function activeRegistrationForClient() {
  const url = dom.swCreationURL();
  const reg = url === undefined ? null : registrationForURL(url);
  return reg && versionsOf(reg).active ? reg : null;
}

// ── Fetch interception (controlled client) ──────────────────────────────────
let fetchSeq = 0;
// (…records of no prototype keyed by the fetch id, not Maps: no `get` / `set` of a page's on the answer's way back)
const pendingFetch = { __proto__: null };   // fetchId → { worker, keepalive, cb: callback(rawResponse | null) }

// The controlling SW's worker handle, or 0 — what routes a controlled client's request: the registry's, read as the
// request is made (sw_registry.rs `swController`). A controller with no `fetch` listener and no router rules never
// intercepts (Handle Fetch skips it), so the whole cross-isolate round-trip is bypassed for messaging/push-only service
// workers.
export const controllerHandle = () => dom.swController(true);
// What answers this client's request of `url` (absolute) — the engine's choice (fetch_rules.rs `fetch_route`), whether
// it is controlled by `ctrl`, the controller handle read as the request was made, the one a ROUTE_SERVICE_WORKER request
// then goes to: a ROUTE_* code (constants.js). (A fetch()'s or an XHR's, by its mode too: fetch-request.js.)
const requestRoute = (url, ctrl, plan) => dom.fetchRoute(url, ctrl ? FETCH_CONTROLLED : 0, '', plan);
// …the controlling service worker's handle where it answers this client's subresource request of `url` — an http(s)
// one's alone — else 0 (for workers.js and font-metrics.js too, which import nothing of this module: an import of it
// would reorder the bundle's initialisers).
// (…its request the engine's `plan` of it, 0 for a worker's import)
export function serviceWorkerFor(url, plan = 0) {
  const ctrl = controllerHandle();
  return ctrl && requestRoute(url, ctrl, plan) === ROUTE_SERVICE_WORKER ? ctrl : 0;
}
realmHooks.serviceWorkerFor = serviceWorkerFor;
// A service worker's answer as a Resource Timing entry reads it (resource_timing.rs `answer`): its status, type and
// headers, and its body's bytes — `bytes`, else those it holds whole (a streamed one's not read for it, which its
// reader reads), the `Timing-Allow-Origin` of the network response it is, where its filtered headers hide it — and, a
// chain of hops the client followed (`swFetchChain`: `hops` past the first), its final URL, redirected: what the worker
// itself followed inside its answer no entry shows. (…the network's response at a hop the worker let through, where its
// request takes one as it does an answer — subresource-host.js `dispatchToWorker` — told by its hops' `timing`)
export const workerAnswerFacts = (resp, bytes = resp.bodyStream ? undefined : resp.body_bytes, hops = 0, url = '') => ({
  bytes, status: resp.status, type: resp.type, headers: resp.headers, tao: resp.tao, timing: resp.timing, encoded: resp.encoded,
  ...(hops > 0 ? { redirected: true, url } : {})
});
// A controlled client's request — `request` as the engine describes it for the network (fetch_request.rs), `chain` its
// hops through the worker `ctrl` (sw_request.rs `SwChain`: Fetch "HTTP fetch" over Handle Fetch, then "HTTP-redirect
// fetch" — each hop the worker's `fetch` event's to answer, a redirect it follows the next hop), `body` its body: each
// hop's request handed to the worker, and what its answer does — the engine's.
// `then.network(hopRequest, hopBody)` for a hop the worker falls through on — the request itself for the first,
// else the request at that hop, the engine's (`swChainFallthrough`): its URL, method and headers, its referrer as
// determined for it, the redirect-taint and the Sec-Fetch-Site latch the worker's redirects made of its URL list (its
// origin "null" past "same-origin", its cookies cross-site at "cross-site"), and that list past one URL (`redirectedFrom`),
// which the network leg carries on (fetch_plan.rs); `then.done(response)` for the
// response the request takes (a followed chain's redirected, at its last hop's URL; an opaque-redirect one where its
// redirect mode is manual); `then.fail(reason)` for a network error (`reason` the engine's, or null for the worker's own).
// `then.alive()` asked as each answer comes, false to drop it (the request aborted or superseded). A `sync` request's
// chain runs to its end before this returns, each answer awaited in place (`interceptFetchSync`) — `then.timeout()`
// where the time `timeLeft()` gives (ms, Infinity for none: what remains of the request's timeout, the hops before having
// spent theirs) passes first.
// Each is also given `leg`, the request's time with the worker as its Resource Timing entry has it (resource_timing.rs
// `WorkerLeg`): `[from, left, false, routed]` — when its last hop was offered to it, 0 for the first (as the request was made),
// and now, as it answered or let it go, and how its rules routed it, undefined where it has none (workers.js `told`).
// Returns what tells the worker of its fetch aborted, with the abort's reason where it has one (`abortRequest`): the
// document's going tells it too, but for a `then.keepalive` request.
export function swFetchChain(ctrl, request, chain, body, then, sync = false, timeLeft = () => Infinity) {
  const intercept = sync ? (h, wire, cb) => {
    const left = timeLeft();
    if (left <= 0) cb({ __timeout: true });
    else interceptFetchSync(h, wire, numberIsFinite(left) ? mathCeil(left) : 0, cb);
  } : (h, wire, cb) => { asked = interceptFetch(h, wire, then.keepalive === true, cb); };
  let asked = 0;   // (…the request of the hop under way)
  const hop = (wire, from) => {
    intercept(ctrl, wire, (swResp, routed) => {
      const leg = [from, realmHooks.performanceNow(), false, routed];
      // (…the answer of a request given up on dropped, a streamed body of it cancelled: `cancelBody`)
      if (then.alive && !then.alive()) { dom.swChainDrop(chain); if (swResp) cancelBody(swResp); return; }
      if (swResp == null) {
        const at = dom.swChainFallthrough(chain);
        if (at === undefined) { then.network(request, body, leg); return; }
        const hopRequest = { ...request, ...jsonParse(at) };
        then.network(hopRequest, hopRequest.method !== 'GET' ? body : '', leg);
        return;
      }
      if (swResp.__networkError) { dom.swChainDrop(chain); then.fail(null, leg); return; }
      if (swResp.__timeout) { dom.swChainDrop(chain); then.timeout(); return; }
      const step = dom.swChainAnswer(chain, swResp.status | 0, swResp.type || 'default', swResp.url || '', !!swResp.redirected, responseHeader(swResp.headers, 'location'), responseHeader(swResp.headers, 'referrer-policy'), swResp.render_url || '');
      // (…a chain its realm no longer keeps: a network error)
      if (step === undefined) { cancelBody(swResp); then.fail(null, leg); return; }
      const kind = step[0];
      if (kind !== 0) cancelBody(swResp);
      if (kind === 3) { then.fail(step[1], leg); return; }
      if (kind === 1) {
        then.done({ status: 0, statusText: '', headers: {}, body: '', body_null: true, url: step[1], type: 'opaqueredirect' }, 0, '', leg);
        return;
      }
      if (kind === 2) { hop(step[1], leg[1]); return; }
      const hops = step[1], hopUrl = step[2];
      // (…an empty response URL list clones the request's: the last hop's)
      if (!swResp.url) swResp.url = hopUrl;
      if (hops > 0 && !swResp.redirected) swResp.redirected = true;
      then.done(swResp, hops, hopUrl, leg);
    });
  };
  const wire = dom.swChainStart(chain, requestBodyBase64(body), clientId());
  if (wire === undefined) then.fail(null);
  else hop(wire, 0);
  return (reason) => abortRequest(asked, reason);
}
// The chain owns a response it does not answer with — a STREAMED one's body is never read, so it is cancelled, or the
// worker pumps into a stream nobody drains.
function cancelBody(swResp) {
  if (swResp.bodyStream) { try { swResp.bodyStream.cancel(); } catch (_) {} }
}
// A controlled client's request answered in place, by the host's `ask` of it (Browser#sw_chain_answer): its answer with the
// request's time with the worker as its `leg` (`swFetchChain`'s), or that time alone where the worker let it through. A
// chain of hops' is told by the host: how long after the request its last was offered to the worker, and left it. (None of
// the real time it waited is the script's: the clock moves on by the worker's own, `hostWait` — in no other's, whose end
// alone takes the wait out of the clock read here.)
export function answeredInPlace(ask) {
  const began = realmHooks.performanceNow();
  const answer = hostWait(ask, true), now = realmHooks.performanceNow();
  if (!answer) return [0, now];
  const { passed, routed } = answer;
  const leg = passed ? [began + passed[0], began + passed[1], false, routed] : [0, now, false, routed];
  if (answer.let_go) return leg;
  answer.leg = leg;
  return answer;
}
// Route a controlled client's request to the SW's `fetch` event — `wire` the request its event is made of, the engine's
// (sw_request.rs) — `cb` called with the raw response shape (for `new Response(shape, url)`), or null to fall through to
// the network. Returns the number the request is asked by.
function interceptFetch(handle, wire, keepalive, cb) {
  const id = ++fetchSeq;
  pendingFetch[id] = { worker: handle, keepalive, cb };
  dom.swAsked(id);
  let ok = false;
  try {
    ok = !!hostObject.serviceWorkerControllerFetch(handle, wire, id, clientRealmTag());
  } catch (_) {}
  if (!ok) { delete pendingFetch[id]; dom.swAnswered(id); cb(null); }   // SW gone → network fallback
  else askedWorker();
  return id;
}
// The fetch controller of the request asked by `id` aborted or terminated, its answer still to come: `event.request`'s
// signal aborts (Create Fetch Event and Dispatch) — or, its answer a stream on its way, the stream is cancelled — with the
// abort's `reason`, as it is now (Fetch "abort a fetch controller": StructuredSerialize), none where it has none or cannot
// be serialized: an "AbortError" there. What the worker answers is dropped as it comes, by whoever asked.
function abortRequest(id, reason) {
  const asked = pendingFetch[id];
  if (asked !== undefined) tellAborted(asked.worker, id, reason);
}
const abortError = () => new DOMException('The user aborted a request.', 'AbortError');
function tellAborted(worker, id, reason) {
  let wire = '';
  if (reason !== undefined) try { wire = encodeMessage(reason, newList()); } catch (_) {}
  try { hostObject.swFetchAbort(worker, id, clientRealmTag(), wire); } catch (_) {}
  askedWorker();
}
// …every one of the document's, as it aborts or goes (HTML "abort a document": its fetch group terminated) — but a
// keepalive request, which outlives it.
realmHooks.abortWorkerRequests = () => {
  for (const id in pendingFetch) if (!pendingFetch[id].keepalive) abortRequest(id);
};
// …and a SYNCHRONOUS request's (a sync XHR's): the same `fetch` event, its answer awaited in place — Handle Fetch is the
// request's whatever its caller waits on — `cb` called before this returns, a timeout's marker where `timeout` ms of the
// worker's time passed first.
// (…the wait none of the script's time, the answer the worker's model time it took from its event's dispatch — its
// virtual time, which the host moved this clock by meanwhile, and its script's. Not the time on its clock it was given
// at, as an async answer's: the worker runs on to its next timer at once for a script waiting in place, past the
// timeout of a request given up on, and a sync XHR after that one read the worker's 200 ms on.)
function interceptFetchSync(handle, wire, timeout, cb) {
  let answer = null;
  const asked = clockNow();
  try { answer = hostWait(() => hostObject.serviceWorkerSyncFetch(handle, wire, clientRealmTag(), timeout), true); } catch (_) {}
  let took = 0;
  try { took = answer == null ? 0 : Number(jsonParse(answer).took) || 0; } catch (_) {}
  // (…the script waiting in place for it, its clock on to the time the answer came: its virtual clock by the worker's
  // virtual time, as the host moved it — Browser#await_worker_reply — and on by the worker's scripts' time beside that,
  // which no event loop of the waiting script's runs through: timers.js `clockAtLeast`)
  if (took > 0) clockAtLeast(asked + took);
  if (answer == null) cb(null);
  else workerAnswered(answer, cb);
}
// fetchSeq / pendingFetch are per-realm, so ids collide across realms — tag THIS realm so the
// response is delivered back to it (not the main realm). 0 = the main/top realm. A WORKER
// client (a controlled dedicated/shared worker fetching through its SW) is its own isolate,
// not a realm: it tags the NEGATIVE of its worker handle, which the response router
// (deliver_worker_messages) resolves to this worker's inbox.
const clientRealmTag = () => realmHooks.isWorker ? -dom.workerHandle() : realmHooks.realmId();
// `cb` called with a worker's answer as its wire carries it (JSON) — null to fall through to the network, a network error's
// marker, or the raw shape the client Response ctor accepts: serializeResponseWire (workers.js) emits it
// (status/statusText/headers/url/type) once its base64 text is bytes again, the wire shape owned by ONE side — and how the
// worker's rules routed the request.
function workerAnswered(respJson, cb) {
  let r;
  try { r = jsonParse(respJson); } catch (_) { cb(null); return; }
  const { routed } = r;
  if (r.fallthrough) cb(null, routed);
  else if (r.networkError) cb({__networkError: true}, routed);
  else if (r.timeout) cb({__timeout: true}, routed);
  else cb(rawFromWire(r), routed);
}
// The SW's respondWith result (host-driven from deliver_worker_messages), run at the time the request was asked at and
// the time the worker spent on it, `spent` and `took` (timers.rs `swAnswered`).
hostSteps.swControllerFetchResponse = hostTask(function (fetchId, respJson, spent = 0, took = 0) {
  atItsTime('f' + (fetchId | 0), dom.swAnswered(fetchId | 0, spent, took), () => {
    const asked = pendingFetch[fetchId | 0];
    if (!asked) return;
    delete pendingFetch[fetchId | 0];
    workerAnswered(respJson, asked.cb);
  });
});

// A STREAMING respondWith (workers.js streamDeliver): the response head arrives first
// (`swFetchStreamStart`), then the body arrives as `swFetchStreamChunk` frames, then a terminal
// `swFetchStreamClose` / `swFetchStreamError`. The client resolves the fetch AT THE HEAD with a
// Response whose body is a live ReadableStream, and enqueues each chunk into it as it lands —
// so the page observes bytes before the SW has finished producing them. Controllers are keyed
// by (per-realm) fetch id, matching pendingFetch.
// Each with how many bytes came, which `over`, where one waits for it (`bodyOver`), is told as the last has — before the
// page is, whose read of it may ask for the entry.
const swStreamControllers = { __proto__: null };
function streamOver(fetchId) {
  const stream = swStreamControllers[fetchId | 0];
  delete swStreamControllers[fetchId | 0];
  if (stream?.over) stream.over(stream.size);
  return stream?.controller;
}
// …and one a request's tainting makes opaque (workers.js `filtered`): the fetch resolved at the head all the same, as a
// browser resolves it, its body none a page reads, its bytes gathered as they land into what a consumer renders, which
// `opaque_rendered` tells of.
const swOpaqueStreams = { __proto__: null };
// (…its frames, the head and the chunks after it, each in turn at the answer's time: timers.js `atItsTime`)
hostSteps.swFetchStreamStart = function (fetchId, metaJson, spent = 0, took = 0) {
  atItsTime('f' + (fetchId | 0), dom.swAnswered(fetchId | 0, spent, took), () => streamStart(fetchId, metaJson));
};
function streamStart(fetchId, metaJson) {
  const asked = pendingFetch[fetchId | 0];
  if (!asked) return;
  const { worker, cb } = asked;
  delete pendingFetch[fetchId | 0];
  let meta;
  try { meta = jsonParse(metaJson); } catch (_) { meta = {}; }
  if (meta.type === 'opaque') {
    const raw = { status: 0, statusText: '', headers: {}, body: '', body_null: true, url: '', type: 'opaque', redirected: false, render_status: meta.render_status, render_ct: meta.render_ct, render_nosniff: meta.render_nosniff, render_url: meta.render_url };
    const stream = { raw, chunks: newList(), settle: null };
    raw.opaque_rendered = new IntrinsicPromise((resolve, reject) => { stream.settle = [resolve, reject]; });
    promiseThen(raw.opaque_rendered, undefined, () => {});   // (…a failed stream's only to what reads it)
    // (…and its fetch aborted, the worker's stream cancelled and what it gathered let go, as a stream's: `streamAborts`)
    raw.opaque_abort = () => {
      delete swOpaqueStreams[fetchId | 0];
      tellAborted(worker, fetchId | 0);
      stream.settle[1](abortError());
    };
    swOpaqueStreams[fetchId | 0] = stream;
    cb(raw, meta.routed);
    return;
  }
  let controller;
  // Tell the SW to cancel its source stream (readable-stream cancel/abort observability).
  const notifySwCancel = () => {
    streamOver(fetchId);
    tellAborted(worker, fetchId | 0);
  };
  const stream = new ReadableStream({
    __proto__: null,
    start(c) { controller = c; },
    // `response.body.cancel()` / `reader.cancel()` fires here — the SW must observe it.
    cancel() { notifySwCancel(); }
  }, NO_MEMBERS);
  const streaming = swStreamControllers[fetchId | 0] = { controller, size: 0, over: null };
  // An AbortController abort cancels the fetch body even while the page is READING it (a locked
  // stream, where the public `cancel()` would throw). fetch.js invokes this hook on abort: notify
  // the SW and error the controller with the abort reason, so a pending read rejects as it should.
  streamAborts.set(stream, (reason) => {
    notifySwCancel();
    try { controller.error(reason || abortError()); } catch (_) {}
  });
  // Hand the live stream to the client Response ctor via the internal wire form (bodyStream) so
  // it carries the head's status / headers / url / type while its body streams (fetch.js).
  cb({
    status:     meta.status,
    statusText: meta.statusText,
    headers:    meta.headers || {},
    body:       '',
    bodyStream: stream,
    url:        meta.url || '',
    type:       meta.type || 'default',
    redirected: !!meta.redirected,
    tao:        meta.tao,
    bodyOver:   (told) => { streaming.over = told; }
  }, meta.routed);
};
hostSteps.swFetchStreamChunk = function (fetchId, bytes) {
  atItsTime('f' + (fetchId | 0), 0, () => streamChunk(fetchId, bytes));
};
function streamChunk(fetchId, bytes) {
  const opaque = swOpaqueStreams[fetchId | 0];
  if (opaque) opaque.chunks[opaque.chunks.length] = bytes;
  const stream = swStreamControllers[fetchId | 0];
  if (!stream) return;
  stream.size += viewByteLength(bytes);
  try { stream.controller.enqueue(bytes); } catch (_) {}
};
hostSteps.swFetchStreamClose = function (fetchId) {
  atItsTime('f' + (fetchId | 0), 0, () => streamClose(fetchId));
};
function streamClose(fetchId) {
  const opaque = swOpaqueStreams[fetchId | 0];
  if (opaque) {
    delete swOpaqueStreams[fetchId | 0];
    const chunks = opaque.chunks;
    let total = 0;
    for (let i = 0; i < chunks.length; i++) total += chunks[i].length;
    const merged = new Uint8Array(total);
    for (let i = 0, at = 0; i < chunks.length; at += chunks[i].length, i++) typedArraySet(merged, chunks[i], at);
    opaque.raw.opaque_render = merged;
    opaque.settle[0]();
  }
  try { streamOver(fetchId)?.close(); } catch (_) {}
};
hostSteps.swFetchStreamError = function (fetchId) {
  atItsTime('f' + (fetchId | 0), 0, () => streamError(fetchId));
};
function streamError(fetchId) {
  swOpaqueStreams[fetchId | 0]?.settle[1](new TypeError('ServiceWorker response body stream errored'));
  delete swOpaqueStreams[fetchId | 0];
  try { streamOver(fetchId)?.error(new TypeError('ServiceWorker response body stream errored')); } catch (_) {}
};
// Report this browsing context as a service-worker client (the host's registry, sw_registry.rs): as its document is
// created, `controller` the worker HTML "create and initialize a Document object" gave it (0 none: bridge.entry.js
// `initializeDocument`) — or with none, as a document no navigation created begins loading. What it is as a client — its
// URL, its frame type, its origin and its storage key's site — the engine's (`swClientFacts`: its navigables'), none where
// it is none or was reported already. A context is a client of its ORIGIN whether or not a worker controls it
// (`matchAll({includeUncontrolled: true})` must see it). The registry's record is then what this realm's controller is
// read of (`swController`), by its client id. (A WORKER client's record is the host's, made as
// the worker is: sw_note_worker_client.)
export function reportAsClient(controller = null) {
  if (realmHooks.isWorker) return;
  const facts = dom.swClientFacts(controller !== null);
  if (facts === null) return;
  const id = clientId();
  // (…a document the host could not note being no client of the registry's, as it is made all the same)
  let noted = true;
  try {
    hostObject.noteClient({
      __proto__: null, realm: realmHooks.realmId(), url: facts[0], frameType: facts[1], controller, origin: facts[2], site: facts[3]
    });
  } catch (_) { noted = false; }
  dom.realmIdentify('clientId', id);
  dom.realmIdentify('swClient', noted);
}
// Notify Controller Change: this client's controller is another now (a claim, Activate's replacement — the registry's,
// browser.rb `sw_controller_told`), which its `controller` reads at once — and a task queued on its event loop (the DOM
// manipulation task source) fires `controllerchange` at its container, its `ready` resolved where its registration
// controls it.
hostSteps.swControllerChanged = function () {
  queueTask(() => {
    dispatchWithOnHandler(serviceWorkerContainer, new Event('controllerchange'));
    maybeResolveReady();
  });
};

// This browsing context was disconnected or discarded: it is no longer a service-worker client, so a reference
// retained to its `navigator.serviceWorker` reports no controller (controller-on-disconnect). Called in its realm, while
// that is still alive, just before disposal.
hostSteps.swClientDiscarded = function () {
  dom.realmIdentify('swClient', false);
};

// A service worker → client message (host-driven from deliver_worker_messages): fire a
// `message` event on this window's navigator.serviceWorker, source = this realm's object of
// the SENDING worker (the host passes the posting worker's handle — postmessage-to-client
// asserts `e.source === controller`), origin its origin (Client.postMessage: the incumbent's,
// not this document's: a srcdoc frame's location has none).
// (…held on its client message queue while that is disabled: `enableClientMessageQueue`)
hostSteps.swDeliverClientMessage = hostTask(function (dataStr, handle) {
  const c = containerOf(serviceWorkerContainer);
  // (…a worker client's enabled from the start, as it has no "the end" to enable it)
  if (c.queueEnabled || realmHooks.isWorker) deliverClientMessage([dataStr, handle]);
  else c.queued[c.queued.length] = [dataStr, handle];
});
// (…a message of `m[0]` from the worker `m[1]`, read by index: a destructuring would walk it by the iterator
// `Array.prototype` has, which a page replaces — and hand it the message)
function deliverClientMessage(m) {
  realmHooks.awaitingRead(m[0]);
  atItsTime('s' + m[1], sentAt(m[0]), () => clientMessage(m[0], m[1]));
}
function clientMessage(dataStr, handle) {
  const m = decodeMessage(dataStr);
  const source = workerObject(handle);
  const origin = parseURL(workerOf(source).scriptURL)?.origin ?? '';
  dispatchWithOnHandler(serviceWorkerContainer, createMessageEvent(messageEventType(m), { data: m.data, origin, source, ports: m.ports }));
}


export const serviceWorkerContainer = new ServiceWorkerContainer(PLATFORM);

// ── The service worker's own view (ServiceWorkerGlobalScope's `serviceWorker` and `registration`) ──
// The worker a service worker's global is, its object of it, and that global's registration: this realm's objects of them
// as any global's are (Service Workers "get the service worker object", "get the service worker registration object"), so
// they follow the registry as every realm's do, told each step in the order the host takes it (browser.rb
// `sw_tell_workers`). Made only in a service worker's isolate (workers.js `installServiceWorkerScope`, through the
// hook `realmHooks.serviceWorkerObjects`).
let ownWorker = null;
realmHooks.serviceWorkerObjects = {
  // …of the worker `handle`, and of the registration `id` at `scope`, in the updateViaCache mode `uvc` its job gives it.
  own(handle, id, scope, uvc) {
    ownWorker = workerObject(handle);
    const registration = registrationObject(id, scope);
    if (uvc) registrationOf(registration).jobUpdateViaCache = uvc;
    return { serviceWorker: ownWorker, registration };
  },
  // …this realm's object of the worker `handle`.
  worker: workerObject
};
