// A worker's global (workers.js `installWorkerScope`), made from the window's snapshot: it drops the Window's
// members (window.js) and the interface objects of the interfaces its kind of worker is not exposed in, and becomes its kind's global scope
// (HTML §10.2.1) — generated from the IDL: its [[Prototype]] its kind's global scope interface's prototype, whose chain runs through WorkerGlobalScope's (WindowOrWorkerGlobalScope's members among its own) to
// EventTarget's; the [Global] interface's own members the global's own properties; its `navigator` a WorkerNavigator
// and its `location` a WorkerLocation. A service worker's is ServiceWorkerGlobalScope's, its state workers.js's.
// (A leaf, which bridge.entry.js imports: workers.js is in an import cycle with blob.js, and its hook asks this one.)

import {
  LAZY_INTERFACES, NOT_EXPOSED_IN, WINDOW_ONLY_MEMBERS, defineDedicatedWorkerGlobalScope, defineServiceWorkerGlobalScope, defineSharedWorkerGlobalScope,
  defineWorkerGlobalScope, defineWorkerLocation, defineWorkerNavigator
} from './generated/bindings.js';
import { NO_ARGUMENTS, PLATFORM, registerInterface } from './webidl.js';
import { isCrossOriginIsolated, isSecure, reportGivenError } from './platform-globals.js';
import { exposeLazyInterfaces } from './interface-objects.js';
import './typed-om.js';
import { cloneFor } from './structured-clone.js';
import { documentOrigin } from './document-origin.js';
import { performance } from './performance.js';
import {
  cancelAnimationFrame, clearTimer, queueMicrotask, requestAnimationFrame, setInterval, setTimeout
} from './timers.js';
import { withholdSecureContextConstructs } from './secure-context.js';
import { atob, btoa } from './encoding.js';
import { createImageBitmap } from './canvas.js';
import { urlPart } from './location.js';
import { navigatorIdentity } from './navigator.js';
import { indexedDB } from './idb.js';
import { caches } from './cache-storage.js';
import { fetch } from './fetch.js';
import { crypto } from './webcrypto.js';
import { windowMemberNames } from './window.js';
// (…and FileReader's and FileReaderSync's bindings, which expose themselves)
import './file-reader.js';
import { EventTarget, installEventHandlerAttrs, markWorkerRealm } from './events.js';
import { closeWorker, importScripts, postToOwner, skipWaiting, swScope, workerKind, workerName } from './workers.js';
import { listConcat, listFilter, listIncludes, realmHooks } from './engine.js';
import { objectEntries, objectHasOwn, objectSetPrototypeOf, reflectApply } from './intrinsics.js';
import { trustedTypePolicies } from './trusted-types.js';

// The global each kind of worker's scope is, as [Exposed] names it.
const WORKER_GLOBALS = { __proto__: null, dedicated: 'DedicatedWorker', shared: 'SharedWorker', service: 'ServiceWorker' };
// The worker's navigator and location: what a window's says of the user agent, its languages and hardware (navigator.js),
// and the worker script's URL, which `updateLocation` keeps (location.js).
const WorkerNavigator = defineWorkerNavigator(navigatorIdentity);
const WorkerLocation = defineWorkerLocation({
  get_href: () => urlPart('href'),
  get_origin: () => urlPart('origin'),
  get_protocol: () => urlPart('protocol'),
  get_host: () => urlPart('host'),
  get_hostname: () => urlPart('hostname'),
  get_port: () => urlPart('port'),
  get_pathname: () => urlPart('pathname'),
  get_search: () => urlPart('search'),
  get_hash: () => urlPart('hash')
});

// (…a worker's global is one of them in its own realm alone, of its kind — which workers.js latches; this realm's
// navigator and location the only objects of theirs)
registerInterface('WorkerGlobalScope', (o) => o === globalThis && workerKind !== null);
registerInterface('DedicatedWorkerGlobalScope', (o) => o === globalThis && workerKind === 'dedicated');
registerInterface('SharedWorkerGlobalScope', (o) => o === globalThis && workerKind === 'shared');
registerInterface('ServiceWorkerGlobalScope', (o) => o === globalThis && workerKind === 'service');
let workerNavigator = null, workerLocation = null, workerFonts = null;
// (…the worker's FontFaceSet as the driver reaches it — font-metrics.js settles a fetched face in it — not through a
// `fonts` a worker script's own `var fonts` shadows)
realmHooks.workerFonts = () => workerFonts || (workerFonts = realmHooks.newFontFaceSet(null));

// (…its event handlers listeners, as a window's are)
const installHandlers = installEventHandlerAttrs;

// The interfaces, made as a worker's realm is — a window's has no use for them (gen_bindings.mjs `classOnly`: no
// page constructs one, a worker's global the platform's): WorkerGlobalScope's members on its prototype, and its kind's
// global scope alone of the three — `{ iface, members }`, its own members to be defined on the global.
function defineWorkerInterfaces(kind) {
  // WorkerGlobalScope's members (WindowOrWorkerGlobalScope's among them): the timers, encoding, cloning and storage the
  // window's are, its `self` the scope, its navigator, location and font set the realm's.
  const WorkerGlobalScope = defineWorkerGlobalScope(EventTarget, {
    get_self: (self) => self,
    get_location: () => workerLocation,
    get_navigator: () => workerNavigator,
    importScripts: (self, urls) => reflectApply(importScripts, undefined, urls),
    get_origin: () => documentOrigin(),
    get_isSecureContext: () => isSecure(),
    get_trustedTypes: trustedTypePolicies,
    get_crossOriginIsolated: () => isCrossOriginIsolated(),
    reportError: (self, e) => reportGivenError(e),
    btoa: (self, data) => btoa(data),
    atob: (self, data) => atob(data),
    setTimeout: (self, handler, timeout, args) => setTimeout(handler, timeout, args),
    clearTimeout: (self, id) => clearTimer(id),
    setInterval: (self, handler, timeout, args) => setInterval(handler, timeout, args),
    clearInterval: (self, id) => clearTimer(id),
    queueMicrotask: (self, callback) => queueMicrotask(callback),
    createImageBitmap_image_options: (self, image, options) => createImageBitmap(image, null, options),
    createImageBitmap_image_sx_sy_sw_sh_options: (self, image, sx, sy, sw, sh, options) =>
      createImageBitmap(image, [sx, sy, sw, sh], options),
    structuredClone: (self, value, options) => cloneFor("Failed to execute 'structuredClone' on 'WorkerGlobalScope': ", value, options),
    get_performance: () => performance,
    get_indexedDB: () => indexedDB,
    get_crypto: () => crypto,
    get_caches: () => caches,
    // (…a worker's FontFaceSet: no document, so no CSS-connected faces and nothing to lay out — `add()` / `check()` /
    // `load()` and a face's own `load()` fetch — made when first asked for)
    get_fonts: () => realmHooks.workerFonts(),
    installEventHandlers: installHandlers
  });
  // (…and `fetch`, which converts its own arguments: a member of the interface as the rest are, where a window's is its own)
  delete globalThis.fetch;
  WorkerGlobalScope.prototype.fetch = fetch;

  // A dedicated worker's and a shared worker's own: its name (WorkerOptions'), postMessage to its owner — the transfer
  // list either form of the call names — `close()`, and a dedicated one's animation frames.
  if (kind === 'dedicated') return defineDedicatedWorkerGlobalScope(WorkerGlobalScope, {
    get_name: () => workerName,
    postMessage_message_transfer: (self, message, transfer) => postToOwner(message, transfer),
    postMessage_message_options: (self, message, options) => postToOwner(message, options.transfer),
    close: () => closeWorker(),
    requestAnimationFrame: (self, callback) => requestAnimationFrame(callback),
    cancelAnimationFrame: (self, handle) => cancelAnimationFrame(handle),
    installEventHandlers: installHandlers
  });
  if (kind === 'shared') return defineSharedWorkerGlobalScope(WorkerGlobalScope, {
    get_name: () => workerName,
    close: () => closeWorker(),
    installEventHandlers: installHandlers
  });

  // (…and a service worker's: its clients, its registration and the ServiceWorker it is, skipWaiting(), and the
  // lifecycle's, fetches' and messages' event handlers — workers.js keeps its state)
  return defineServiceWorkerGlobalScope(WorkerGlobalScope, {
    get_clients: () => swScope.clients,
    get_registration: () => swScope.registration,
    get_serviceWorker: () => swScope.serviceWorker,
    skipWaiting: () => skipWaiting(),
    installEventHandlers: installHandlers
  });
}

// (…of the interface objects `interfaces` has by their names: an operation of its objects', or its own)
function withholdWindowOnlyMembers(interfaces) {
  for (let i = 0, list = objectEntries(WINDOW_ONLY_MEMBERS); i < list.length; i++) {
    const iface = interfaces[list[i][0]], members = list[i][1];
    if (iface === undefined) continue;
    for (let j = 0; j < members.length; j++) {
      const member = members[j];
      delete iface.prototype[member];
      delete iface[member];
    }
  }
}

realmHooks.installWorkerGlobals = function () {
  markWorkerRealm();
  const scope = defineWorkerInterfaces(workerKind);
  for (let i = 0, list = windowMemberNames(); i < list.length; i++) { const name = list[i]; delete globalThis[name]; }
  // (…and the members exposed in a Window alone of the interfaces a worker has — DOMMatrix's stringifier and
  // setMatrixValue, which parse CSS…)
  withholdWindowOnlyMembers(globalThis);
  // (…and the interface objects of those not exposed in its kind of worker: a worker has no Node, no MouseEvent, a
  // service worker no XMLHttpRequest, no FileReaderSync, a dedicated one no Clients)
  for (let i = 0, list = listConcat(NOT_EXPOSED_IN.Worker, NOT_EXPOSED_IN[WORKER_GLOBALS[workerKind]]); i < list.length; i++) {
    const name = list[i];
    delete globalThis[name];
  }
  // (…and the Typed OM's, made as the worker first reads one)
  realmHooks.withholdWindowOnlyMembers = withholdWindowOnlyMembers;
  realmHooks.exposedMembers = (name, members) => {
    const withheld = objectHasOwn(WINDOW_ONLY_MEMBERS, name) ? WINDOW_ONLY_MEMBERS[name] : NO_ARGUMENTS;
    return listFilter(members, (member) => !listIncludes(withheld, member));
  };
  exposeLazyInterfaces(listFilter(LAZY_INTERFACES.typedOM, (name) => !listIncludes(NOT_EXPOSED_IN.Worker, name)));
  exposeLazyInterfaces(LAZY_INTERFACES.trustedTypes);
  workerNavigator = new WorkerNavigator(PLATFORM);
  workerLocation = new WorkerLocation(PLATFORM);
  objectSetPrototypeOf(globalThis, scope.iface.prototype);
  scope.members.defineMembers(globalThis);
  // (…and none of what a secure context alone has, a worker of a page that is none: as its owner is)
  if (!isSecure()) withholdSecureContextConstructs();
};
