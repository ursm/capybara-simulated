// The Window interface (HTML §7.2.2), [Global]: its members are the global object's own (Web IDL §3.7.5), generated
// from its IDL (generated/bindings.js `defineWindow`) and defined where the snapshot is — but the [LegacyUnforgeable]
// ones, defined as a window realm is made (`initRealm`): a worker's global is made from the same snapshot, and
// drops the rest (worker-globals.js). Each member answers for the window its `this` is: this realm's global, or —
// through a WindowProxy, or another realm's member called on it — another window, whose realm's own steps it goes on to.
//
// A window's state the driver and the other realms set lives in its realm's hooks (engine.js `realmHooks`), none
// of it on its global: its `top` and `parent` (a frame's, which the realm builder wires), its name, status and
// opener, whether a script may close it, and the current event.

import { CROSS_ORIGIN_WINDOW_PROPERTIES, NOT_EXPOSED_IN, defineBarProp, defineExternal, defineWindow } from './generated/bindings.js';
import { EventTarget, installEventHandlerAttrs } from './events.js';
import {
  childFrameCount, focusWindow, isCrossOriginIsolated, isSecure,
  openWindow, postMessageToSelf, reportError, screen, scrollWindow, visualViewport, windowScrollX, windowScrollY
} from './platform-globals.js';
import { cloneFor } from './structured-clone.js';
import { putForward } from './webidl.js';
import { STATE_INITIAL_ABOUT_BLANK, hasState } from './native-query-shadow.js';
import { documentOrigin, opaqueOriginRefusal } from './document-origin.js';
import { performance } from './performance.js';
import { cancelIdleCallback, requestIdleCallback } from './idle.js';
import {
  cancelAnimationFrame, clearTimer, queueMicrotask, queueTask, requestAnimationFrame, setInterval, setTimeout
} from './timers.js';
import { alert, confirm, print, prompt } from './dialogs.js';
import { atob, btoa } from './encoding.js';
import { focusChanged } from './handles.js';
import { createImageBitmap } from './canvas.js';
import { history } from './history.js';
import { defineLocationObject, location } from './location.js';
import { navigator } from './navigator.js';
import { indexedDB } from './idb.js';
import { caches } from './cache-storage.js';
import { crypto } from './webcrypto.js';
import { localStorage, sessionStorage } from './storage.js';
import { customElements } from './custom-elements.js';
import { matchMedia, viewportHeight, viewportWidth } from './media-query.js';
import { getComputedStyle } from './style-proxy.js';
import { getSelection } from './selection.js';
import { DOMException } from './dom-exception.js';
import { nidOf } from './node-identity.js';
import { windowIndices, windowNamedProperty } from './dom-nodes.js';
import { dom, engineOf, hooksOf, hostNamespace, hostObject, hostSteps, isSameOriginDomainWindow, listIncludes, parentOf, protoless, rawWindowOf, realmGlobalOf, realmHooks, stepsOf, topOf } from './engine.js';
import { objectDefineProperty, objectGetOwnPropertyDescriptor, objectSetPrototypeOf, reflectApply } from './intrinsics.js';

// BarProp (HTML §7.2.2.5), generated from its IDL: whether a part of the window's chrome is visible — every one of a
// window that is no popup.
// A Window's storage areas, where its document has a storage key — none for an opaque origin (HTML "obtain a storage
// key" fails).
function storageOfDocument(name, area) {
  const why = opaqueOriginRefusal({ data: "Storage is disabled inside 'data:' URLs." });
  if (why) throw new DOMException(`Failed to read the '${name}' property from 'Window': ${why}`, 'SecurityError');
  return area;
}
const barProp = defineBarProp({ init() {}, get_visible: () => true });
// External (HTML §11.3.4), generated from its IDL: the search-provider operations, which do nothing.
const externalBinding = defineExternal({ init() {}, AddSearchProvider() {}, IsSearchProviderInstalled() {} });
const bars = {
  locationbar: barProp.create(), menubar: barProp.create(), personalbar: barProp.create(),
  scrollbars: barProp.create(), statusbar: barProp.create(), toolbar: barProp.create()
};
const external = externalBinding.create();

// The member steps, for the window `win` — this realm's global, which the generated binding's check found `this` to be
// (or a WindowProxy of it).
// Which window `win` is to the engine's window state (navigables.rs `window_keys`): the key the host gave a window
// `window.open` made — the realm of its first document, which outlives the realms its navigations replace it with, so a
// reference held across one still asks about the window it is — else its realm's id.
// (…asked of its own realm's engine bindings, as its steps ask the rest)
const windowKey = (win) => engineOf(win).realmWindowKey() ?? hooksOf(win).realmId();
// The realm whose script calls a method of a window: the entry realm — the entered context's where none is entered by
// name (navigables.rs `entryRealm`, `enteredGlobal`) — this realm's for none known.
function callerRealm() {
  const entry = dom.entryRealm();
  if (entry >= 0) return entry;
  try { return hostNamespace.contextOf(dom.enteredGlobal()) ?? realmHooks.realmId(); } catch (_) { return realmHooks.realmId(); }
}
// …and whether its browsing context is gone, its frame removed (navigables.rs `browsingContextDiscarded`): asked of the
// engine only where some realm is discarded, none is the common page's.
const discarded = (win) => engineOf(win).discardedRealms[0] !== 0 && engineOf(win).browsingContextDiscarded();
// …and whether it is the isolate's page, the top-level window the host made it for (realm 0's), not a window
// `window.open` made in it nor a frame.
const ownPage = (win) => windowKey(win) === 0 && parentOf(win) === win;
// The driver's: whether this window `window.open` made in this isolate is gone — its browsing context discarded, 2 —
// or closing, 1, or neither, 0 (RealmWindow) — and its close by the user (Capybara's `Window#close`), at once: its
// document unloaded, its frames' with it, and its browsing context discarded (HTML "close a top-level traversable", no
// page asked whether it may be: the driver's own windows' close fires no `beforeunload` either,
// Browser#fire_document_teardown).
hostSteps.windowState = () => (discarded(globalThis) ? 2 : dom.windowClosed(windowKey(globalThis)) ? 1 : 0);
// Whether the document a navigation of this window to `url` makes keeps its Window — the engine's (document_init.rs
// `keeps_window`, HTML "create and initialize a Document object"): `csp` its response's, `origin` the document's where
// its URL does not say it (an about:blank one's, its initiator's).
hostSteps.keepsWindowFor = (url, csp, origin) => dom.keepsWindowFor(url, csp ?? null, origin ?? null);
// …whether its document is its initial about:blank, what a navigation of it judges its opener policy by
// (navigation_fetch.rs `CoopEnforcement`); and its session history let go of as it leaves its browsing context group for
// a Browser of its own (`hand_over_window_traversable`).
hostSteps.initialAboutBlank = () => hasState(globalThis.document, STATE_INITIAL_ABOUT_BLANK);
hostSteps.releaseWindowHistory = () => dom.releaseWindowHistory();
// …and the sandboxing a navigation of its navigable to a response of Content-Security-Policy `csp` is made with: its
// popup sandboxing flag set and the response's (realm_location.rs `pageSandbox`, HTML's finalSandboxFlags).
hostSteps.navigationSandbox = (csp) => dom.pageSandbox(csp ?? null);
// …and its page's browsing context left for another group: the windows its documents opened none of its from then on.
hostSteps.forgetPageOpenings = () => dom.forgetPageOpenings();
hostSteps.closeWindowNow = function () {
  const key = windowKey(globalThis);
  if (discarded(globalThis)) return;
  dom.closeWindow(key);
  discardWindow(globalThis, key);
};
// A task "the end" queues for the document a navigation made in the window of realm `realm` — one `window.open` made in
// this isolate — its DOMContentLoaded or its load (`step`, for document `generation`: bridge.entry.js
// `queueTaskOfTheEnd`, which the window's realm asks this of), run as a task of the page's event loop, the isolate's
// one (HTML: one event loop for an agent's windows): after the tasks queued before it — a message its script posted to
// its opener, which that one hears before the load (WPT replace-before-load/form-submit-popup.html) — none of them run
// under its parse; `ahead` of them, the DOMContentLoaded one (the load in turn: a task of this window's event loop, which
// overtakes none of the tasks another window queued on it before). None of a document replaced since: its realm gone,
// or loading another. (…the window's own, where the page's document is destroyed — its window closed, the isolate kept as
// the host of the windows it made (browser.rb `destroy_page`) — whose tasks run no more: the window's event loop the
// one that goes on)
// (…set as the page's document is destroyed: `discardRealms`)
let pageDestroyed = false;
realmHooks.queueTaskOfTheEnd = (realm, step, generation, ahead) => {
  const run = () => hooksOf(realmGlobalOf(realm))?.taskOfTheEnd?.(step, generation);
  if (pageDestroyed !== true) return queueTask(run, 0, ahead);
  hooksOf(realmGlobalOf(realm))?.queueTask?.(run, ahead);
};
// …a task of this realm's event loop, queued for another realm (`realmHooks.queueTaskOfTheEnd`).
realmHooks.queueTask = (fn, ahead = false) => queueTask(fn, 0, ahead);
// …and realms `realms` — a closed page's and its frames', its isolate the host of the windows it made (browser.rb
// `destroy_page`) — discarded: inert, no task of theirs runnable (HTML "destroy a document").
hostSteps.discardRealms = (realms) => {
  for (let i = 0; i < realms.length; i++) dom.discardRealm(realms[i]);
  if (listIncludes(realms, realmHooks.realmId())) pageDestroyed = true;
  // (…the host told the event loop has no work left of theirs: timers.rs `idle`)
  dom.timersIdle();
};
// …a task of its own event loop, queued on its global whichever realm's `close()` asked (HTML "queue a global task …
// given thisArg's relevant global object"): after what it was asked before, before what it is asked after — a message
// posted to it after its close is never delivered.
// (…none where the user declines to unload its page: HTML "definitely close" returns, the window open still — and closing
// no more, as Chrome has it: navigables.rs `reopen_window` — its system focus never moved: a window closing keeps it
// until it is discarded)
realmHooks.queueWindowClose = (key) => queueTask(() => {
  if (!hostSteps.promptToUnload()) {
    engineOf(globalThis).reopenWindow(key);
    hostObject.windowRealmsChanged?.();
    return;
  }
  discardWindow(globalThis, key);
});
// …its document unloaded, then its browsing context discarded: its realm inert — no task of it runs after, a message
// posted to it after its close among them (HTML: a task whose document is not fully active is not runnable).
function discardWindow(win, key) {
  stepsOf(win).fireWindowUnloadDeep();
  engineOf(win).discardWindow(key);
  engineOf(win).discardRealm(hooksOf(win).realmId());
  // (…the system focus its opener's window's where it had it: navigables.rs `discard_window`)
  focusChanged();
  hostObject.windowRealmsChanged?.();
}

const windowSteps = {
  // ── Its browsing context
  get_window: (win) => win,
  get_self: (win) => win,
  get_document: (win) => hooksOf(win).document,
  get_name: (win) => engineOf(win).windowName(),
  set_name(win, value) {
    engineOf(win).setWindowName(value);
    // (…a frame's, which its parent's window finds it by: the gate of its named access)
    const parent = rawWindowOf(parentOf(win));
    if (parent && parent !== win) stepsOf(parent).registerNavigableName(value);
  },
  get_location: () => location,
  get_history: () => history,
  get_customElements: () => customElements,
  get_locationbar: () => bars.locationbar,
  get_menubar: () => bars.menubar,
  get_personalbar: () => bars.personalbar,
  get_scrollbars: () => bars.scrollbars,
  get_statusbar: () => bars.statusbar,
  get_toolbar: () => bars.toolbar,
  get_status: (win) => hooksOf(win).windowStatus,
  set_status(win, value) { hooksOf(win).windowStatus = value; },
  // A window a script opened closes when asked: closing at once — `closed`, no window its name finds — keeping the system
  // focus until its browsing context is discarded (navigables.rs `focus_chain`, `discard_window`), and closed as a task
  // of its event loop
  // (HTML "close a top-level traversable"): its document asked whether it may be unloaded (`beforeunload`, the user's
  // answer the driver's dialog policy's: browser.rb `prompt_page_to_unload` — none closed where declined), then unloaded, its browsing
  // context then discarded, its realm lingering inert. Any other ignores it, as a browser does a tab the user opened.
  // The isolate's page — a window of a browsing context group of its own — is the host's to close the same way, where
  // it is script-closable (Browser#script_close). A frame's closes nothing. None but where the calling script's
  // browsing context is familiar with the window's and allowed by sandboxing to navigate it (navigables.rs
  // `close_allowed`): the caller the entry realm (`callerRealm`).
  close(win) {
    if (!engineOf(win).closeAllowed(callerRealm(), hooksOf(win).realmId())) return;
    const key = windowKey(win);
    if (engineOf(win).closeWindow(key)) {
      hostObject.windowRealmsChanged?.();
      hooksOf(win).queueWindowClose(key);
    } else if (ownPage(win)) hostObject.windowClose?.();
  },
  get_closed: (win) => discarded(win) || engineOf(win).windowClosed(windowKey(win)) || (ownPage(win) && engineOf(win).traversableClosing()),
  // HTML `stop()`: "stop loading" its navigable (bridge.entry.js `realmHooks.stopLoading`), none for a window with none
  stop(win) { if (!discarded(win)) hooksOf(win).stopLoading(); },
  focus: () => focusWindow(),
  blur() {},
  // ── Other browsing contexts
  // (…the window itself — HTML's `frames` getter returns this's relevant realm's WindowProxy — whose child frames by index
  // its named properties object answers: dom-nodes.js `windowIndices`)
  get_frames: (win) => win,
  get_length: () => childFrameCount(),
  // (…none for a window whose browsing context is gone: HTML's `top`, `parent`, `opener` and `frameElement` getters)
  get_top: (win) => (discarded(win) ? null : topOf(win)),
  // Its browsing context's opener — a realm of this isolate, as every window of its browsing context group is (the
  // engine's) — none once its page disowned it (`opener = null`): the window that opened a top-level one, or the one
  // whose `window.open` last chose it, a frame's too, which has one only so (navigables.rs `set_opener`). Any other
  // value a page sets replaces the member ([Replaceable]).
  get_opener(win) {
    if (discarded(win)) return null;
    const opener = parentOf(win) !== win ? engineOf(win).childOpener() : engineOf(win).windowOpener(windowKey(win));
    return opener >= 0 ? realmHooks.frameWindowProxyFor(opener) : null;
  },
  set_opener(win, value) {
    if (value !== null) objectDefineProperty(win, 'opener', { __proto__: null, value, writable: true, enumerable: true, configurable: true });
    else if (parentOf(win) === win) engineOf(win).disownOpener(windowKey(win));
    else engineOf(win).disownChildOpener();
  },
  get_parent: (win) => (discarded(win) ? null : parentOf(win)),
  // The container — null to a document not same origin-domain with its node document, a cross-origin or sandboxed one
  // (HTML §7.2.3.4).
  get_frameElement(win) {
    const el = hooksOf(win).frameContainer;
    const parent = parentOf(win);
    if (!el || parent === win || discarded(win)) return null;
    // (…by the origins' keys and domains: an opaque one shared — a child that inherited it — same, a new one not)
    return isSameOriginDomainWindow(rawWindowOf(parent)) ? el : null;
  },
  open: (win, url, target, features) => openWindow(url, target, features),
  get_navigator: () => navigator,
  get_clientInformation: () => navigator,
  get_originAgentCluster: () => dom.originAgentCluster(),
  // ── User prompts
  alert_none: () => alert(''),
  alert_message: (win, message) => alert(message),
  confirm: (win, message) => confirm(message),
  prompt: (win, message, value) => prompt(message, value),
  print: () => print(),
  // (…to this window: another's is this realm's post to it, its source this window — `postMessage` below)
  // ── CSSOM View
  matchMedia: (win, query) => matchMedia(query),
  get_screen: () => screen,
  // (…none for a document no longer fully active: CSSOM View)
  get_visualViewport: () => (dom.documentFullyActive() ? visualViewport : null),
  moveTo() {},
  moveBy() {},
  resizeTo() {},
  resizeBy() {},
  get_innerWidth: () => viewportWidth(),
  get_innerHeight: () => viewportHeight(),
  get_scrollX: () => windowScrollX(),
  get_pageXOffset: () => windowScrollX(),
  get_scrollY: () => windowScrollY(),
  get_pageYOffset: () => windowScrollY(),
  scroll_options: (win, options) => scrollWindow(options.left, options.top, false),
  scroll_x_y: (win, x, y) => scrollWindow(x, y, false),
  scrollTo_options: (win, options) => scrollWindow(options.left, options.top, false),
  scrollTo_x_y: (win, x, y) => scrollWindow(x, y, false),
  scrollBy_options: (win, options) => scrollWindow(options.left, options.top, true),
  scrollBy_x_y: (win, x, y) => scrollWindow(x, y, true),
  // (…no window chrome and no screen offset: the window fills the display's corner, its outer size its inner one)
  get_screenX: () => 0,
  get_screenLeft: () => 0,
  get_screenY: () => 0,
  get_screenTop: () => 0,
  get_outerWidth: () => viewportWidth(),
  get_outerHeight: () => viewportHeight(),
  get_devicePixelRatio: () => dom.devicePixelRatio(),
  getComputedStyle: (win, elt, pseudoElt) => getComputedStyle(elt, pseudoElt),
  get_event: (win) => hooksOf(win).currentEvent,
  getSelection: () => getSelection(),
  // ── WindowOrWorkerGlobalScope
  get_origin: () => documentOrigin(),
  get_isSecureContext: () => isSecure(),
  get_crossOriginIsolated: () => isCrossOriginIsolated(),
  reportError: (win, e) => reportError(e),
  btoa: (win, data) => btoa(data),
  atob: (win, data) => atob(data),
  setTimeout: (win, handler, timeout, args) => setTimeout(handler, timeout, args),
  clearTimeout: (win, id) => clearTimer(id),
  setInterval: (win, handler, timeout, args) => setInterval(handler, timeout, args),
  clearInterval: (win, id) => clearTimer(id),
  queueMicrotask: (win, callback) => queueMicrotask(callback),
  createImageBitmap_image_options: (win, image, options) => createImageBitmap(image, null, options),
  createImageBitmap_image_sx_sy_sw_sh_options: (win, image, sx, sy, sw, sh, options) =>
    createImageBitmap(image, [sx, sy, sw, sh], options),
  structuredClone: (win, value, options) => cloneFor("Failed to execute 'structuredClone' on 'Window': ", value, options),
  get_indexedDB: () => indexedDB,
  get_performance: () => performance,
  get_caches: () => caches,
  get_crypto: () => crypto,
  requestAnimationFrame: (win, callback) => requestAnimationFrame(callback),
  cancelAnimationFrame: (win, handle) => cancelAnimationFrame(handle),
  get_sessionStorage: () => storageOfDocument('sessionStorage', sessionStorage),
  get_localStorage: () => storageOfDocument('localStorage', localStorage),
  // ── Obsolete
  captureEvents() {},
  releaseEvents() {},
  get_external: () => external,
  requestIdleCallback: (win, callback, options) => requestIdleCallback(callback, options),
  cancelIdleCallback: (win, handle) => cancelIdleCallback(handle)
};

// …each the steps of `this` window's realm: a member of this realm called on another window (`frames[0].scrollTo`
// read off this realm's global and called on the frame's) is the other window's, which its own realm's steps answer —
// after Web IDL's security check: on a window not same origin-domain (IsPlatformObjectSameOrigin), only HTML's
// CrossOriginProperties may be called (a SecurityError for the rest,
// `Object.getOwnPropertyDescriptor(window, 'document').get.call(frame)`).
// (…an attribute's getter, the hot `document` among them, with no rest of arguments to gather; an operation's arguments by
// position, every one a fixed number the binding converted, the most of them createImageBitmap's six: no array to make per
// call, and no spread to run a page's iterator)
function otherWindow(win, crossOrigin) {
  const raw = rawWindowOf(win);
  if (!crossOrigin && raw !== globalThis && !isSameOriginDomainWindow(raw)) {
    throw new DOMException('Blocked a frame from accessing a cross-origin frame.', 'SecurityError');
  }
  return raw;
}
// (…its named property getter its named properties object's, of this realm's window: dom-nodes.js)
const impl = { installEventHandlers: installEventHandlerAttrs, namedGetter: (win, name) => windowNamedProperty(name) };
// A post is its incumbent's — the realm whose script called `postMessage`, which this realm's operation finds as it is
// called (`installWindowInterface`): the message's source that realm's window, its origin that realm's (HTML "window
// post message steps" 8) — to another window through its WindowProxy here (`postMessage.call(frame, …)` as
// `frame.postMessage(…)`), or to this one from another realm's script (`realmHooks.postMessageAs`).
// Both overloads go on as one: a target origin and a transfer list, the dictionary's members read as its conversion read
// them.
let postIncumbent = null, postTargetSteps = null;
const postMessageTo = (win, message, targetOrigin, transfer) => {
  const incumbent = postIncumbent ?? globalThis;
  if (postTargetSteps !== null) return postTargetSteps(incumbent, message, targetOrigin, transfer);
  const raw = otherWindow(win, true);
  return raw === globalThis && incumbent === globalThis
    ? postMessageToSelf(message, targetOrigin, transfer)
    : realmHooks.postMessageAs(raw, incumbent, message, targetOrigin, transfer);
};
impl.postMessage_message_targetOrigin_transfer = postMessageTo;
impl.postMessage_message_options = (win, message, options) => postMessageTo(win, message, options.targetOrigin, options.transfer);
for (const [name, steps] of Object.entries(windowSteps)) {
  // (…a getter or an operation: no setter but `location`'s, which is no step here, is one cross-origin)
  const crossOrigin = !name.startsWith('set_') && CROSS_ORIGIN_WINDOW_PROPERTIES.has(name.replace(/^get_/, '').split('_')[0]);
  const windowStepsOf = (raw) => (raw === globalThis ? steps : hooksOf(raw).windowSteps[name]);
  impl[name] = name.startsWith('get_')
    ? (win) => {
      if (win === globalThis) return steps(win);
      const raw = otherWindow(win, crossOrigin);
      return windowStepsOf(raw)(raw);
    }
    : (win, a, b, c, d, e, f) => {
      if (win === globalThis) return steps(win, a, b, c, d, e, f);
      const raw = otherWindow(win, crossOrigin);
      return windowStepsOf(raw)(raw, a, b, c, d, e, f);
    };
}

// The host names a new top-level window (`window.open`'s target name, a named form or link target) before its document
// loads. (A frame's navigable is named by its container: navigables.rs.)
hostSteps.setWindowName = function (n) {
  dom.setWindowName(n == null ? '' : String(n));
};
// Make the global a Window, where the snapshot is — once every interface the members take is registered (bridge.entry.js,
// after the element interfaces): its state, then its members (GlobalEventHandlers' and WindowEventHandlers' among them,
// its listeners as an element's handlers are), configurable, which every realm made from the snapshot has already. A
// worker's realm drops them (`windowMemberNames`, worker-globals.js).
let windowInterface = null;
let generatedPostMessage = null, generatedOpen = null;
let postOperation = null, openOperation = null;
export function prepareWindowInterface() {
  realmHooks.windowSteps = windowSteps;
  realmHooks.document = null;
  realmHooks.windowStatus = '';
  realmHooks.currentEvent = undefined;
  // (…`Window` the interface whose prototype the global inherits from: `self.constructor === Window`, `self instanceof
  // Window` and the class string its prototype's)
  const made = defineWindow(EventTarget, impl);
  windowInterface = made.members;
  windowInterface.defineMembers(globalThis);
  generatedPostMessage = globalThis.postMessage;
  generatedOpen = globalThis.open;
  // (…and the global's prototype chain Web IDL's for a [Global] interface: Window.prototype, the named properties object
  // (WindowProperties), EventTarget.prototype — its members its own, its EventTarget methods inherited. The named
  // properties object answers a window's named properties — an element's id or name — and, for the WindowProxy this
  // global is not, its child navigables by index.)
  const windowProperties = windowInterface.namedPropertiesObject(EventTarget.prototype, windowIndices);
  objectSetPrototypeOf(made.iface.prototype, windowProperties);
  objectSetPrototypeOf(globalThis, made.iface.prototype);
}
export function windowMemberNames() {
  return windowInterface.names;
}

// …and as a window realm is made from it, its document and its [LegacyUnforgeable] members — `window`, `document`,
// `location`, `top` — which no worker's realm may have: non-configurable, they could not be dropped; its Location's
// too (location.js `defineLocationObject`).
// (…and its `postMessage` an operation of the engine's (`incumbentOperation`): a native function pushes no frame of its
// own, so the incumbent it finds is its caller's realm — where the binding's own steps, functions of this realm, would
// find this one — kept for the steps the binding goes on to as they run (`postIncumbent`))
export function installWindowInterface(document) {
  realmHooks.document = document;
  // (…none of the interface objects of those exposed in no Window — a worker's, its scope's: a window has no
  // WorkerNavigator, no FetchEvent — that the bindings made as the realm was)
  for (let i = 0, list = NOT_EXPOSED_IN.Window; i < list.length; i++) { const name = list[i]; delete globalThis[name]; }
  dom.setRealmDocument(nidOf(document));
  windowInterface.defineUnforgeables(globalThis);
  defineLocationObject();
  // (…its `location` written through a WindowProxy, by the script `incumbent` is the global of: platform-globals.js)
  realmHooks.setLocationBy ??= (value, incumbent) => putForward(globalThis, 'location', value, incumbent);
  // (…made once: a Window kept as its Document is renewed keeps its `postMessage`)
  postOperation ??= dom.incumbentOperation(function (incumbent, ...args) { return postMessageAs(incumbent, this, args); }, 'postMessage', 1);
  // …and its `open` one too: the window it answers with is the one WindowProxy of that browsing context, which here is
  // the calling script's realm's — its incumbent's — not this realm's own of it: `frame.open('', '_self') === frame`
  // from the frame's parent, as Chrome and Firefox have it — and this realm's own script calling it on another's Window
  // (`open.call(frame, '', '_self') === frame`), whose steps answer with that realm's.
  openOperation ??= dom.incumbentOperation(function (incumbent, ...args) {
    const opened = reflectApply(generatedOpen, this, args);
    if (opened === null || opened === incumbent) return opened;
    return hooksOf(incumbent)?.windowOf?.(rawWindowOf(opened)) ?? opened;
  }, 'open', 0);
  operationOf('postMessage', postOperation);
  operationOf('open', openOperation);
}
// A call of this realm's Window `postMessage` on `win` — this realm's window, or a WindowProxy of another's — as realm
// `incumbent`'s script made it: its arguments converted as the operation's overloads convert them, the post its
// incumbent's (`postIncumbent`). Also what a WindowProxy's own `postMessage` runs (platform-globals.js), with the steps
// it keeps for its window (`steps`): the arguments converted as this realm's window's, and the post those steps' — which
// a WindowProxy of a window gone answers too, as HTML's does, where its window is no Window of any realm's to call the
// operation on. (Every call of the binding's operation comes here, so a post a conversion makes — a page's getter of an
// options member posting — has its own incumbent and steps, and this one's back as it returns.)
export function postMessageAs(incumbent, win, args, steps = null) {
  const outerIncumbent = postIncumbent, outerSteps = postTargetSteps;
  postIncumbent = incumbent;
  postTargetSteps = steps;
  try {
    return reflectApply(generatedPostMessage, steps === null ? win : globalThis, args);
  } finally {
    postIncumbent = outerIncumbent;
    postTargetSteps = outerSteps;
  }
}
// The global's member `name` the operation `operation`, in place of the one generated.
function operationOf(name, operation) {
  const member = objectGetOwnPropertyDescriptor(globalThis, name);
  if (member.value === operation) return;
  member.value = operation;
  objectDefineProperty(globalThis, name, protoless(member));
}

