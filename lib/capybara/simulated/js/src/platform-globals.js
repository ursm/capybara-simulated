// The Window's own steps: its screen and visual viewport, its scroll and focus,
// error reporting, the WindowProxy of another realm's window (`frameWindowProxyFor`)
// with its cross-origin Window and Location, cross-realm postMessage, window.open,
// and the unload steps.

import {
  ErrorEvent, Event, EventTarget, PageRevealEvent, createBeforeUnloadEvent, createMessageEvent,
  dispatchWithOnHandler, eventState, firePageTransitionEvent, installEventHandlerAttrs, listenersOf
} from './events.js';
import { parseURL } from './url-parse.js';
import { ACTIVATION_STICKY, SANDBOXED_MODALS, documentOrigin, realmURL, sandboxed } from './document-origin.js';
import {
  CROSS_ORIGIN_LOCATION_KINDS,
  CROSS_ORIGIN_LOCATION_PROPERTIES,
  CROSS_ORIGIN_WINDOW_KINDS,
  CROSS_ORIGIN_WINDOW_PROPERTIES,
  defineCSSNamespace,
  defineScreen,
  defineScreenOrientation,
  defineVisualViewport
} from './generated/bindings.js';
import { unitValue } from './typed-om.js';
import { highlightRegistry } from './highlights.js';
import { transferListFrom } from './bytes.js';
import {
} from './native-query-shadow.js';
import { frameRealmOf } from './handles.js';
import { isConnected } from './walk.js';
import {
  PLATFORM,
  incumbentOperation,
  incumbentStepsOf,
  interfaceCheck,
  makeSlots,
  rejectedPromise,
  resolvedPromise,
  slotsOf,
  objectCreate
} from './webidl.js';
import { isDiscarded } from './document-state.js';
import { childNavigableContainers, logAncestorRefused, logPopupBlocked, logPopupRefused } from './dom-nodes.js';
import { internalMethods, location } from './location.js';
import { ERROR_PROTOTYPES } from './own-realm.js';
import { documentBaseURL } from './base-url.js';
import { queueTask } from './timers.js';
import { fireEvent } from './dispatch.js';
import { acceptSerialized, installPorts, peerOf, postRemote } from './message-port.js';
import { discardSerialization, readMessage, serializeWithTransfer } from './structured-clone.js';
import { DOMException, crossOriginSecurityError, dataCloneError, refusalInWordsOf } from './dom-exception.js';
import { logUncaught } from './console.js';
import { realmNested } from './realm-nesting.js';
import { viewportHeight, viewportWidth } from './media-query.js';
import {
  dom, engineOf, hooksOf, hostNamespace, hostObject, hostSteps, isSameOriginDomainWindow, isWindow, listConcat, listEach, listIndexOf, listPush, markWindowProxy,
  membersOf, newList, NO_ARGUMENTS, pageList, protoless, rawWindowOf, realmGlobalOf, realmHooks, realmOfGlobal,
  topOf
} from './engine.js';
import {
  arrayIsArray, InternalMap, InternalSet, InternalWeakMap,
  objectGetOwnPropertyDescriptor, reflectApply, reflectDefineProperty,
  reflectDeleteProperty, reflectGet, reflectGetOwnPropertyDescriptor, reflectGetPrototypeOf, reflectHas,
  reflectOwnKeys, reflectSet, regExpTest, stringIndexOf, stringSlice
} from './intrinsics.js';
import { GONE_WINDOW, postMessageAs, windowCall, windowGet, windowPutLocation } from './window.js';
import { SCREEN_FIELD_WIDTH as SCREEN_WIDTH, SCREEN_FIELD_HEIGHT as SCREEN_HEIGHT, SCREEN_FIELD_COLOR_DEPTH as SCREEN_COLOR_DEPTH } from './generated/engine/viewport.js';

// `screen.orientation` (Screen Orientation), generated from its IDL — an EventTarget (it announces `change` as the
// device rotates). A fixed viewport never rotates, so `change` never fires — but the EventTarget surface has to exist
// regardless, because listening is unconditional in the wild and an object that is truthy-but-not-an-EventTarget passes
// an `if (screen.orientation)` guard and then throws on addEventListener. Values match headless Chrome on a desktop
// profile, down to `lock()` rejecting NotSupportedError (a desktop's orientation cannot be locked) and `unlock()` being
// a no-op. Made by the platform alone: the one `screen` has.
const ScreenOrientation = defineScreenOrientation(EventTarget, {
  get_type: () => 'landscape-primary',
  get_angle: () => 0,
  lock: () => rejectedPromise(new DOMException('screen.orientation.lock() is not available on this device.', 'NotSupportedError')),
  unlock() {},
  installEventHandlers: installEventHandlerAttrs
});

// Screen (CSSOM View §4.3), generated from its IDL: the DISPLAY, not the window — it stays put while `resize_to` moves
// the viewport, as a real browser's does, and it is what `maximize` / `fullscreen` resize back to. Its size and colour
// depth are the engine's (viewport.rs `SCREEN`), which the Ruby side's `Browser::SCREEN_SIZE` reads too; all of it is
// available (no taskbar takes any). Made by the platform alone: the Window's one (window.js), its orientation its own.
const Screen = defineScreen({
  init(slots) { slots.orientation = new ScreenOrientation(PLATFORM); },
  get_width: () => dom.screen(SCREEN_WIDTH),
  get_height: () => dom.screen(SCREEN_HEIGHT),
  get_availWidth: () => dom.screen(SCREEN_WIDTH),
  get_availHeight: () => dom.screen(SCREEN_HEIGHT),
  get_colorDepth: () => dom.screen(SCREEN_COLOR_DEPTH),
  get_pixelDepth: () => dom.screen(SCREEN_COLOR_DEPTH)
});
export const screen = new Screen(PLATFORM);

// …and the container the driver reads, whatever the page may see — its navigable's (navigables.rs `ownContainer`): its
// realm is linked to it as it is made, before its document's first script runs (Chrome: `frameElement` there already);
// none for a top-level document, nor a frame's removed.
Object.defineProperty(realmHooks, 'frameContainer', { __proto__: null,
  get() { return dom ? dom.ownContainer() : null; }
});

// The current settings object's API base URL: the realm's document base URI (which honours `<base href>`, and which a
// srcdoc document inherits), falling back to its location — NOT a fixed top-level URL, so `new otherRealm.Request("rel")`
// resolves against otherRealm's base (request/multi-globals url-parsing).
export function apiBaseURL() {
  return globalThis.document ? documentBaseURL(globalThis.document) : realmURL();
}

// The origin KEY — what makes two origins the same one: what postMessage's target origin is matched by, and the origin
// part of the storage key a BroadcastChannel is scoped to (realm_location.rs `storage_key_text`) — the engine's
// (realm_location.rs `originKey`). For a tuple (non-opaque) origin it's the serialized origin string. For an OPAQUE
// origin (serialized as "null" — a sandboxed / data: / srcdoc context) every context has its OWN unique opaque origin,
// so a bare "null" can't be the key: two unrelated opaque contexts would collide and cross-talk. A stable per-realm
// token instead (made on first use), so this context only matches peers sharing its EXACT opaque origin — its own
// realm, plus any worker that INHERITED it (a blob: worker created here: the agent cluster) and any frame that did (an
// about:blank / srcdoc child, document_init.rs `documentCreate`). A worker is handed its key explicitly at spawn
// (`setOriginKey`), so it never makes one.
realmHooks.originKey = () => dom.originKey();

// The number of the window's child navigables, `window.length` (HTML: its document's child navigables).
export function childFrameCount() {
  return childNavigableContainers().length;
}

// scrollX / scrollY (and the deprecated pageXOffset / pageYOffset
// aliases) reflect the scrolling element's offsets. Discourse's
// `route-scroll-manager` service reads `window.scrollY` to assert
// scroll position before/after route transitions; without live
// getters every poll lands on 0 even after a `scrollIntoView`.
export const windowScrollX = () => dom.viewportScroll(0);
export const windowScrollY = () => dom.viewportScroll(1);
// VisualViewport (CSSOM View §8), generated from its IDL: the window's visual viewport — no pinch zoom and no on-screen
// keyboard, so it is the layout viewport, unscaled, at its origin: its size the window's (the engine's), its page offsets
// the window's scroll. Apps listen to its `resize` (Mastodon's composer, chat UIs), which the resize steps fire at it as
// they do at the window (bridge.entry.js); no `scroll` comes, as its offsets never move. Made by the platform alone: the
// Window's one (window.js).
const VisualViewport = defineVisualViewport(EventTarget, {
  get_offsetLeft: () => 0,
  get_offsetTop: () => 0,
  get_pageLeft: () => windowScrollX(),
  get_pageTop: () => windowScrollY(),
  get_width: viewportWidth,
  get_height: viewportHeight,
  get_scale: () => 1,
  installEventHandlers: installEventHandlerAttrs
});
export const visualViewport = new VisualViewport(PLATFORM);
// The window's scrolls (CSSOM View): the VIEWPORT's, kept on the root — which is what `window.scrollY` reads:
// `page.execute_script("window.scrollTo(0, 0)")` and Discourse's logo-refresh path scroll the page so — whatever element
// is the scrolling element, a quirks page with none among them. `scroll` and `scrollTo` to a position, `scrollBy` by an
// offset — a promise of the scroll's completion. (The Window's, window.js, which converted the arguments.)
export function scrollWindow(x, y, by) {
  dom.scrollViewport(x, y, by);
  return resolvedPromise();
}
// This realm's own id, as the host knows it — 0 for the main realm. Every JS→host call that
// names a browsing context (port endpoints, the focus chain) identifies itself through this.
// (…the one its engine ops are bound to, which a realm whose frame was removed keeps: its context's lookup answers none
// then, which named it the top page's)
realmHooks.realmId = function () {
  return dom ? dom.realmId : hostNamespace.contextOf(globalThis) || 0;
};
// `window.focus()` — HTML "focusing steps" applied to a navigable rather than an element: the focus back to what its
// document has focused (focus_update.rs `focus_window`). There is no window manager to raise, so nothing else happens.
// (The Window's, window.js, whose `blur()` is the no-op it is in every modern browser: the spec says user agents may
// ignore it.)
export function focusWindow() {
  dom.focusWindow();
}

// The `CSS` namespace (its binding generated from the IDL: `defineCSSNamespace`). `escape` is CSSOM's "serialize an
// identifier", the engine's (dom.rs `cssEscape`) — Turbo Drive scopes its `querySelector` to a frame with
// `turbo-frame#${CSS.escape(id)}`. `supports`' two forms are the style engine's (cssom_decl.rs): does the declaration
// `property: value` parse as one the engine implements — the judgement the declaration setter makes, so
// `CSS.supports('line-height', '-1')` and `el.style.lineHeight = '-1'` cannot disagree — and, given one argument, a
// `<supports-condition>` or a bare declaration (`CSS.supports('display: grid')`), evaluated as an `@supports` rule
// evaluates it. `registerProperty` registers a custom property with the document's style engine
// (registered_properties.rs). The Typed OM's factories, a unit value of each unit's, are its too (typed-om.js) — some
// sixty functions, so the namespace is made as a window first reads it (dom-class-aliases.js `installLazyInterfaces`).
export const makeCSSNamespace = () => defineCSSNamespace({
  escape: (ident) => dom.cssEscape(ident),
  supports_property_value: (property, value) => dom.declSupports(property, value),
  supports_conditionText: (conditionText) => dom.declSupportsCondition(conditionText),
  registerProperty({ name, syntax, inherits, initialValue }) {
    const refused = dom.registerProperty(name, syntax, inherits, initialValue);
    if (refused !== undefined) throw new DOMException("Failed to execute 'registerProperty' on 'CSS': " + refused[1], refused[0]);
  },
  get_highlights: highlightRegistry,
  unit: unitValue
});

// The realm's cross-origin isolated capability (HTML): a window's, its top-level document served
// `Cross-Origin-Opener-Policy: same-origin` and `Cross-Origin-Embedder-Policy: require-corp` (or `credentialless`) —
// `initRealm`'s, as the browser says, a frame's its top-level document's; a dedicated or shared worker's, its
// creating window's, and a service worker's never (`installWorkerScope`). Without it the realm has no
// SharedArrayBuffer constructor — Chrome 154's and Firefox 157's have none (measured): a page feature-detecting one
// took its buffers for shared ones — and shares none it posts; its shared buffers (a shared WebAssembly.Memory's) are
// shared all the same.
export const isCrossOriginIsolated = () => dom.crossOriginIsolated();
// …and whether it is a secure context: a window's by its top-level document, a worker's as its owner's was
// (navigables.rs `secure_context`).
export const isSecure = () => dom.secureContext();
// (…the browsing context group of this isolate's window, and the window, the host's to say: realm_location.rs
// `agent_cluster_key`)
hostSteps.setBrowsingContextGroup = (group, window) => dom.setBrowsingContextGroup(String(group), String(window));
// (…and its session history, the host's: session_history.rs `HISTORIES`)
hostSteps.setSessionHistory = (id) => dom.setSessionHistory(id);
hostSteps.setServiceWorkerRegistry = (partition) => dom.setServiceWorkerRegistry(partition);
export function setCrossOriginIsolated(isolated) {
  // (…and its agent cluster keyed by its origin, not its site: HTML "obtain a similar-origin window agent")
  dom.setCrossOriginIsolation(isolated === true);
  if (isolated !== true) delete globalThis.SharedArrayBuffer;
}

// `reportError(error)` — HTML "report the exception": fire a cancelable `error`
// ErrorEvent on the global, then, only if no listener cancelled it, log to the
// console. This is also the channel a throwing event-loop callback surfaces
// through (e.g. queueMicrotask), so it must fire the `error` event — NOT the
// promise-rejection channel — to match real-browser behavior.
let reportingError = false;
// (…`callback` the callback that threw it, where one did; `here`, of the place of the script that is running, where `e`
// tells none of its own)
export function reportError(e, callback = null, here = false) {
  realmHooks.reportException(e, (ev) => logUncaught(e, thrownDetail(e, ev)), null, callback, here);
}
// …the `reportError()` a page calls (HTML "report an exception" of what no script threw), which reads nothing by code of
// the page's and is of the place it is called from (Chrome and Firefox).
export function reportGivenError(e) {
  reportError(e, null, true);
}
realmHooks.reportError = reportError;
// (…the host's module evaluations' too: a module script's rejection reported as HTML "run a module script" reports it —
// v8_runtime.rb `evaluate(report:)`)
hostSteps.reportError = reportError;
// …a script's own exception, `filename` where it was run: the location of an exception that carries none of its own — a
// SyntaxError its source threw as it compiled, a thrown value that is no Error — line 1, column 1 of it (Chrome, for a
// javascript: URL's).
realmHooks.reportScriptError = function (e, filename) {
  realmHooks.reportException(e, (ev) => logUncaught(e, thrownDetail(e, ev)), { filename, lineno: 1, colno: 1 });
};
// …the same steps for the driver's own callers, which log in their own words (`log`, run only where no listener
// cancelled the event): a script the PARSER ran, whose exception reached no `window.onerror` at all before.
// An Error of ANY realm (the brand, not `instanceof`: a cross-realm callback's error is no instance of this realm's
// Error), or a DOMException of any realm (its slots: its class string is its own) — asked of nothing of the page's.
const IS_DOM_EXCEPTION = interfaceCheck('DOMException');
function isErrorObject(e) {
  return dom.isNativeError(e) || IS_DOM_EXCEPTION(e);
}
// The message an exception's report has, which HTML leaves to the implementation: V8's, as Chrome shows it — `Uncaught `,
// then an Error's "Name: message" read by no getter of the page's, a thrown value's string ("exception" where making it
// throws) and, of one `reportError()` was `given`, what V8 says of it with no code of the page's run. Firefox's is
// "Error: x" of an Error and "uncaught exception: x" of anything else: neither has the bare string, and what a page or a
// test makes of the rest was written against one of them — and the engine's own errors read as V8 words them here.
// (…a DOMException's its name and message, as it is thrown: `reportError()` of one is "Uncaught " alone in Chrome 159,
// "AbortError: x" in Firefox 162)
function uncaughtMessage(e, given) {
  return `Uncaught ${thrownString(e, given)}`;
}
function thrownString(e, given) {
  try {
    // (…an Error to V8 too, which finds no `name` or `message` of it that is not a getter's)
    if (IS_DOM_EXCEPTION(e)) return e.name && e.message ? `${e.name}: ${e.message}` : e.name || e.message;
    return given || dom.isNativeError(e) ? dom.thrownText(e) : String(e);
  } catch (_) {
    return 'exception';
  }
}
// The console's line of a thrown value, running nothing of the page's: the text its report made — the exception's own
// where a muted one's told the page nothing — and an Error's stack, by its realm's own `stack` getter alone (one a page
// redefined is not called) or the text a page put there.
const STACK_GETTER = Reflect.getOwnPropertyDescriptor(new Error(), 'stack')?.get;
realmHooks.stackGetter = STACK_GETTER;
export function thrownDetail(e, ev) {
  const text = ev && ev.message !== MUTED_ERROR.message ? ev.message : uncaughtMessage(e, true);
  if (!dom.isNativeError(e)) return text;
  const own = reflectGetOwnPropertyDescriptor(e, 'stack'), getter = own?.get;
  const native = getter !== undefined && (getter === STACK_GETTER || getter === hooksOf(globalOfAnchor(e) ?? globalThis)?.stackGetter);
  const stack = native ? reflectApply(getter, e, NO_ARGUMENTS) : own?.value;
  // (…its frames alone: the lines before them are the name and message it was made with, which a page amends)
  if (typeof stack !== 'string') return text;
  const frames = stringIndexOf(stack, '\n    at ');
  if (frames >= 0) return text + stringSlice(stack, frames);
  return native ? text : `${text}\n${stack}`;
}
// The URL of the script a location of the engine's (`exceptionSite`) is in: code the page's document compiled its document's, as
// it was when the script ran where that is known.
const scriptURL = (site) => site[2] || (site[1] ? realmURL() : '');
// HTML "extract error information" of `e`, for the event that tells of it at no window's `error` (a `navigateerror`).
export function errorInformation(e) {
  // (…one the bindings made with too many frames of theirs above the page's for its `stack` to hold any: the script running)
  const site = dom.exceptionSite(e, isErrorObject(e), '', null, true);
  return { __proto__: null, message: uncaughtMessage(e, false), filename: scriptURL(site) || realmURL(), lineno: site[3] ?? 0, colno: site[4] ?? 0, error: e };
}
realmHooks.reportException = function reportException(e, log, where = null, callback = null, given = false) {
  // Re-entrancy guard: an `error` handler (`window.onerror` / an `error`
  // listener) that itself throws is reported too — but firing ANOTHER `error`
  // event for it would recurse unboundedly. While already reporting, skip the
  // event and just log, matching browsers (error reporting is not re-entrant).
  if (reportingError) {
    try { log(); } catch (_) {}
    return;
  }
  let cancelled = false, ev = null;
  reportingError = true;
  try {
    // (…where it was thrown, and none of it for a classic script whose errors are muted — HTML "report an exception",
    // the engine's: script.rs `exceptionSite` — an inline script's or other code the page's document compiled at the
    // document's URL, as Chrome and Firefox report it)
    const site = dom.exceptionSite(e, isErrorObject(e), where?.filename ?? '', callback, given);
    const muted = site[0], lineno = site[3], colno = site[4];
    const at = site[1] === undefined ? where : { filename: scriptURL(site), lineno, colno };
    ev = new ErrorEvent('error', muted ? MUTED_ERROR : {
      __proto__: null,
      cancelable: true,
      message:    uncaughtMessage(e, given),
      error:      e,
      ...at
    });
    cancelled = !fireEvent(globalThis, ev);
  } catch (_) {} finally { reportingError = false; }
  // (…a dedicated worker's reported on at its Worker, and logged where that ends: workers.js)
  if (cancelled || (ev && realmHooks.forwardUnhandledError?.(ev))) return;
  try { log(ev); } catch (_) {}
};
// …the ErrorEvent such an exception's report fires: "Script error.", no URL, line or column, and no error.
const MUTED_ERROR = Object.freeze({ __proto__: null, cancelable: true, message: 'Script error.', filename: '', lineno: 0, colno: 0, error: null });

// "Report the exception" of an error the platform raises with no exception object — ResizeObserver's loop error: an
// ErrorEvent of `message` alone, its `error` null and its location the document at 0:0 (Chrome), then the console where
// no listener cancelled it.
realmHooks.reportLoopError = function (message) {
  if (reportingError) return;
  let cancelled = false;
  reportingError = true;
  try {
    const ev = new ErrorEvent('error', { __proto__: null, cancelable: true, message, filename: realmURL(), lineno: 0, colno: 0, error: null });
    cancelled = !fireEvent(globalThis, ev);
  } catch (_) {} finally { reportingError = false; }
  if (!cancelled) logUncaught(message, message);
};

// The cross-realm global associated with `anchor` (its [[Realm]]), or null when
// same-realm / no realm info / no realm support. rusty_racer's
// `RustyRacer.contextOf(value)` maps ANY value (function or object) to its
// realm id; `contextGlobal(id)` is that realm's global.
//
// The callback paths below call it, where the OVERWHELMING majority of callbacks
// are same-realm (the event dispatch keeps its own copy of this, events.js
// `invokeEntries`, which records the id as well). `selfRealmId` memoizes THIS realm's own id (constant per realm) so the
// same-realm case is a single `contextOf` + integer compare — it never pays the
// second `contextGlobal` native crossing (rule 3).
let selfRealmId;
function globalOfAnchor(anchor) {
  try {
    const NS = hostNamespace;
    if (anchor) {
      if (selfRealmId === undefined) selfRealmId = realmHooks.realmId();
      const id = NS.contextOf(anchor);
      if (id != null && id !== selfRealmId) {
        const g = NS.contextGlobal(id);
        if (g && g !== globalThis) return g;
      }
    }
  } catch (_) {}
  return null;
}

// ── WindowProxy (cross-realm window references) ──
// A reference from THIS realm (the observer) to ANOTHER same-page realm's window
// is a Proxy over that realm's raw global — what a cross-origin one exposes gated,
// its `postMessage` posting as the realm whose script calls it (V8's incumbent,
// `incumbentOperation`). Transparent for everything else
// (reads/writes/getters/constructors forward to the raw global). Cached per
// target realm so identity holds: `iframe.contentWindow` === a later `e.source`
// from that frame === `parent` seen from inside it.
const __winProxyByTarget = new InternalMap();   // targetRealmId -> this realm's proxy for it
// …and by the window's raw global, which outlives its place in that map: a window gone is that proxy still where another window
// kept it.
const __winProxyByGlobal = new InternalWeakMap();
const __winProxyPost     = new InternalWeakMap();   // proxy -> its postMessage's steps, of (incumbent, ...arguments)
const __winProxyRetarget = new InternalWeakMap();   // proxy -> its retargeting: (realmId, rawGlobal) => void
function ownRealmId() {
  if (selfRealmId === undefined) {
    try { selfRealmId = realmHooks.realmId(); } catch (_) {}
  }
  return selfRealmId;
}
// What a cross-origin Window and Location expose (HTML CrossOriginProperties, generated from the table in
// script/gen_bindings.mjs, its names checked against the IDL): what a WindowProxy of another origin's window answers
// to (`frameWindowProxyFor`) — a frame's, or a pop-up's of its opener's browsing context group, whatever its site — and
// the members of another realm's window that may be called on it (window.js). Reading anything else (most notably `document`) throws a
// SecurityError; these stay reachable so postMessage / frame-navigation / opener handshakes keep working across origins.
// The driver keeps no member of its own on a window (engine.js `realmHooks`): a cross-origin WindowProxy answers what
// HTML says it does and nothing else. The bindings reach another realm's hooks by its raw global (engine.js
// `rawWindowOf`, `hooksOf`), never through a WindowProxy.
// HTML's CrossOriginPropertyFallback: what a cross-origin object answers `undefined` for, where any other key is a
// SecurityError — so a promise resolving to a cross-origin window resolves (`then`), and @@toStringTag and friends ask
// nothing of the other origin.
const CROSS_ORIGIN_FALLBACK_SYMBOLS = new InternalSet([Symbol.toStringTag, Symbol.hasInstance, Symbol.isConcatSpreadable]);
const isCrossOriginFallback = (prop) => prop === 'then' || CROSS_ORIGIN_FALLBACK_SYMBOLS.has(prop);
const FALLBACK_DESCRIPTOR = { value: undefined, writable: false, enumerable: false, configurable: true };
// HTML's CrossOriginGetOwnPropertyHelper: the descriptor of a cross-origin property of kind `kind` (the generated
// table's) — unenumerable and configurable, an operation's its function `value`, an attribute's the accessors its kind
// exposes of `get` and `set` — each of them this realm's, made once per object, never the target's own.
function crossOriginDescriptor(kind, value, get, set) {
  if (kind === 'method') return { __proto__: null, value, writable: false, enumerable: false, configurable: true };
  return { __proto__: null, get: kind === 'set' ? undefined : get, set: kind === 'get' ? undefined : set, enumerable: false, configurable: true };
}
// …a WindowProxy's, its `postMessage` `postMessage`: each function the steps of this realm's own member (window.js), on the
// window it is called on.
function crossOriginWindowDescriptors(postMessage) {
  const functions = new InternalMap([['postMessage', { value: postMessage }]]);
  const made = (prop, kind) => {
    if (kind === 'method') {
      return { value: objectGetOwnPropertyDescriptor({ [prop]() { return windowCall(this, prop); } }, prop).value };
    }
    return {
      get: objectGetOwnPropertyDescriptor({ get [prop]() { return windowGet(this, prop); } }, prop).get,
      set: prop === 'location' ? dom.incumbentOperation(function (incumbent, v) { windowPutLocation(this, v, incumbent); }, 'set location', 1) : undefined
    };
  };
  return (prop) => {
    const kind = CROSS_ORIGIN_WINDOW_KINDS[prop];
    let own = functions.get(prop);
    if (own === undefined) functions.set(prop, own = made(prop, kind));
    return crossOriginDescriptor(kind, own.value, own.get, own.set);
  };
}
// …and a WindowProxy's indexed keys: array indices, which name its child navigables (HTML §7.2.3.3).
const isArrayIndex = (prop) => typeof prop === 'string' && regExpTest(/^(0|[1-9][0-9]*)$/, prop) && Number(prop) < 4294967295;
// A cross-origin `Location` exposes ONLY the `href` SETTER and `replace()` (HTML
// CrossOriginProperties for Location); every other member — the `href` getter,
// `assign`, `protocol`, `reload`, … — throws SecurityError. `location` itself IS a
// cross-origin-readable Window property, so `frame.location` returns this wrapper rather
// than throwing; the wrapper then guards the members. Proxied over a shadow object, not the
// raw Location — whose members are its own unforgeable (non-configurable) properties, which a
// Proxy over it could neither hide nor answer with a function of its own — the descriptors it
// reports configurable, as HTML's cross-origin [[GetOwnProperty]] has them. It is a Location of the
// raw one's window all the same, so this realm's own members called on it are that one's: what they
// throw is their security check's (location.js). Cached per raw Location so identity is stable
// across reads.
const __crossLocByRaw = new InternalWeakMap();
function crossOriginLocation(rawLoc) {
  let w = __crossLocByRaw.get(rawLoc);
  if (!w) __crossLocByRaw.set(rawLoc, w = crossOriginLocationIn(slotsOf(rawLoc, 'Location').realm));
  return w;
}
// …the Location of the window of raw global `raw` as this realm has it: the window's own to an origin the same — and still, once a
// `document.domain` write has parted the two, to a realm that had it before, as it is one object to HTML, and guards itself
// (`guardLocation`).
const hadLocations = new InternalWeakMap();
realmHooks.locationOf = (raw) => {
  const own = reflectGet(raw, 'location', raw);
  if (isSameOriginDomainWindow(raw)) {
    hadLocations.set(own, true);
    return own;
  }
  return hadLocations.has(own) ? own : crossOriginLocation(own);
};
// …and that of a window gone, `win` the WindowProxy: its navigations go nowhere.
const goneLocations = new InternalWeakMap();
realmHooks.goneLocation = (win) => {
  let made = goneLocations.get(win);
  if (made === undefined) goneLocations.set(win, made = goneLocationIn());
  return made;
};
const goneLocationIn = () => crossOriginLocationIn({ window: null, errors: ERROR_PROTOTYPES, Location: { __proto__: null, set_href() {}, replace() {} } });
// A cross-origin Location whose steps are those of `realm`'s (own-realm.js `ownRealm`).
function crossOriginLocationIn(realm) {
  // (…each function the steps of this realm's own member, on the Location it is called on, its name that member's — the
  // engine's native operation, handed the incumbent, as a same-origin Location's members are: HTML
  // CrossOriginGetOwnPropertyHelper)
  const members = { __proto__: null };
  listEach(membersOf(CROSS_ORIGIN_LOCATION_PROPERTIES), (prop) => {
    const { value, set } = objectGetOwnPropertyDescriptor(location, prop);
    const own = (operation, name) => operation && incumbentOperation(incumbentStepsOf(operation), name, 1);
    members[prop] = crossOriginDescriptor(CROSS_ORIGIN_LOCATION_KINDS[prop], own(value, prop), undefined, own(set, `set ${prop}`));
  });
  // (…HTML's CrossOriginGetOwnPropertyHelper, then CrossOriginPropertyFallback: a SecurityError for anything else —
  // `'pathname' in location` throws, as Chrome and Firefox do)
  const own = (prop) => {
    if (typeof prop === 'string' && members[prop]) return { ...members[prop], __proto__: null };
    if (isCrossOriginFallback(prop)) return protoless({ ...FALLBACK_DESCRIPTOR });
    throw crossOriginSecurityError();
  };
  const refuse = () => { throw crossOriginSecurityError(); };
  const w = new Proxy(objectCreate(null), { __proto__: null,
    get(_t, prop) {
      const d = own(prop);
      if ('value' in d) return d.value;
      throw crossOriginSecurityError();                                     // the `href` GETTER
    },
    set: dom.incumbentOperation(function (incumbent, _t, prop, val, receiver) {
      const { set } = own(prop);
      if (!set) throw crossOriginSecurityError();
      reflectApply(incumbentStepsOf(set), receiver, [incumbent, val]);
      return true;
    }, 'set', 4),
    has(_t, prop) { return own(prop) !== undefined; },
    // (…HTML's CrossOriginOwnPropertyKeys: the CrossOriginProperties' names, then the fallback keys)
    ownKeys() { return listConcat(membersOf(CROSS_ORIGIN_LOCATION_PROPERTIES), 'then', membersOf(CROSS_ORIGIN_FALLBACK_SYMBOLS)); },
    getOwnPropertyDescriptor: (_t, prop) => own(prop),
    getPrototypeOf() { return null; },
    // (…HTML's SetImmutablePrototype: its prototype, null, kept — set to null, it is)
    setPrototypeOf(_t, proto) { return proto === null; },
    preventExtensions() { return false; },
    defineProperty: refuse,
    deleteProperty: refuse
  });
  makeSlots(w, 'Location').realm = realm;
  return w;
}

// This realm's own Location, to a script of an origin a `document.domain` write parted this realm's from (HTML
// IsPlatformObjectSameOrigin): a cross-origin object's internal methods — the prototype null, any property but `href` to set
// and `replace` a SecurityError, the caller's. (An unforgeable property is not to be hidden by a Proxy nor told another: its
// keys and those descriptors stay what they are.) Taken up at the first write in the agent, no property read before one
// paying for the question.
let guarded = false;
realmHooks.refuseCrossOrigin = () => { throw crossOriginSecurityError(); };
realmHooks.guardLocation = () => {
  if (guarded) return;
  guarded = true;
  const closedTo = (incumbent) => incumbent !== globalThis && !dom.sameOriginDomainRealm(realmOfGlobal(globalThis), realmOfGlobal(incumbent));
  // (…the internal method `name`: `own` for a script this Location is open to, `other` for one it is closed to)
  const guard = (name, length, own, other) => {
    internalMethods[name] = dom.incumbentOperation(function (incumbent, t, a, b, c) {
      return closedTo(incumbent) ? other(incumbent, t, a, b, c) : own(incumbent, t, a, b, c);
    }, name, length);
  };
  const refuse = (incumbent) => hooksOf(incumbent).refuseCrossOrigin();
  // (…a property a cross-origin Location has, its own steps asking who calls them; one of CrossOriginPropertyFallback; any other)
  const property = (own, fallback) => (incumbent, t, prop, b, c) => {
    if (typeof prop === 'string' && CROSS_ORIGIN_LOCATION_KINDS[prop] !== undefined) return own(incumbent, t, prop, b, c);
    return isCrossOriginFallback(prop) ? fallback() : refuse(incumbent);
  };
  const guardProperty = (name, length, own, fallback) => guard(name, length, own, property(own, fallback));
  const get = (incumbent, t, prop, receiver) => reflectGet(t, prop, receiver);
  const getAcross = property(get, () => undefined);
  guard('get', 3, get, (incumbent, t, prop, receiver) => (prop === 'href' ? refuse(incumbent) : getAcross(incumbent, t, prop, receiver)));
  guardProperty('has', 2, (incumbent, t, prop) => reflectHas(t, prop), () => true);
  guardProperty('getOwnPropertyDescriptor', 2, (incumbent, t, prop) => reflectGetOwnPropertyDescriptor(t, prop), () => protoless({ ...FALLBACK_DESCRIPTOR }));
  const set = (incumbent, t, prop, value, receiver) => {
    const steps = incumbentStepsOf(reflectGetOwnPropertyDescriptor(t, prop)?.set);
    if (steps === undefined) return reflectSet(t, prop, value, receiver);
    reflectApply(steps, receiver, [incumbent, value]);
    return true;
  };
  guard('set', 4, set, (incumbent, t, prop, value, receiver) => (prop === 'href' ? set(incumbent, t, prop, value, receiver) : refuse(incumbent)));
  guard('getPrototypeOf', 1, (incumbent, t) => reflectGetPrototypeOf(t), () => null);
  guard('setPrototypeOf', 2, (incumbent, t, proto) => proto === reflectGetPrototypeOf(t), (incumbent, t, proto) => proto === null);
  guard('defineProperty', 3, (incumbent, t, prop, descriptor) => reflectDefineProperty(t, prop, descriptor), refuse);
  guard('deleteProperty', 2, (incumbent, t, prop) => reflectDeleteProperty(t, prop), refuse);
};

// What the WindowProxy of a window gone is of once its realm is another document's (`succeeded`): no window's global.
const NO_WINDOW = { __proto__: null };
function frameWindowProxyFor(targetRealmId) {
  if (targetRealmId == null) return null;
  let raw;
  try { raw = hostNamespace.contextGlobal(targetRealmId); } catch (_) { return null; }
  if (!raw) return null;
  // Same realm → the real global (`window === self === globalThis`, never a proxy).
  const selfId = ownRealmId();
  if (raw === globalThis || targetRealmId === selfId) return globalThis;
  let p = __winProxyByTarget.get(targetRealmId) ?? __winProxyByGlobal.get(raw);
  if (p) return p;
  let targetId = targetRealmId;
  // (…`postMessage`, its length and name the IDL operation's — and its message's source the window of the realm whose
  // script called it, HTML's incumbent (`incumbentOperation`): a frame's script posting through a WindowProxy its page
  // holds — `top.w.postMessage(…)` — posts as the frame, not as the page, HTML "window post message steps" 8. Its steps
  // kept by the proxy (`__winProxyPost`), which another realm's Window binding called on the proxy goes on to with the
  // incumbent IT found: window.js `postMessageTo`.)
  const postSteps = function (incumbent, realm, message, targetOrigin, transfer) {
    // (…none delivered to a window whose browsing context is gone: its task, of a document not fully active, never runs —
    // its realm's number another document's now, a page's that left its browsing context group. One of another origin's is
    // not asked about its target origin either: Chrome and Firefox)
    live();
    if (!gone || sameOriginDomain()) validatePostMessageTargetOrigin(targetOrigin, realm);
    return realmHooks.postMessageRealm(incumbentRealm(incumbent), gone ? null : targetId, realm, message, targetOrigin, transfer);
  };
  // (…the proxy's own `postMessage` this realm's Window operation called on it, its arguments converted by its overloads
  // as a browser's are — the dictionary's `transfer` read before its `targetOrigin`, a third argument the legacy form's
  // whatever the second is — and then these steps, its window gone or not)
  // (…what it throws, whatever window it is called on, its function's realm's: the target window's (`raw`) for a same-origin
  // one, whose own it is; this realm's for a cross-origin one, whose functions are this realm's (HTML
  // CrossOriginGetOwnPropertyHelper) — and so the window it is called on where it is called on none)
  const pmsg = dom.incumbentOperation(function (incumbent, ...args) {
    const same = sameOriginDomain(), win = this ?? (same ? p : globalThis);
    return postMessageAs(incumbent, win, args, win === p ? postSteps : null, same ? raw : globalThis);
  }, 'postMessage', 1);
  // Whether this proxy's window is same origin-domain with this realm (HTML IsPlatformObjectSameOrigin) — over a fixed
  // target `raw` — can only change when the OBSERVER realm's origin changes, or a `document.domain` write moves either
  // origin's domain — and a freshly built child realm is created with an INHERITED (about:blank) origin, then
  // `updateLocation` sets its real one AFTER its parent/top proxies exist. A plain "memoize true" cache captured
  // that transient inherited origin: a cross-origin child whose parent proxy was touched pre-navigation (parent ===
  // child origin then) memoized same-origin=true and never re-evaluated, leaving `parent.document` readable for the
  // frame's life (a cross-origin SOP hole). Key the cache on the observer's CURRENT origin and the isolate's count of
  // domain moves instead (`domainWrites`, a word the engine moves on a write and on a document's origin given another
  // domain — a window's next document in the realm it keeps): the hot stable-origin path still returns the cached result
  // (rule 3), but the first read after either moved recomputes. A target that goes on to another document in a realm
  // of its own retargets the proxy (`realmHooks.retargetWindowProxy`), which resets the memo with it.
  let memoOrigin = null, memoDomains = 0, memoResult = false;
  // (…frozen once its window is gone — its realm disposed, its arena dropped (`gone`): what it last was, the global it
  // pins answering the same-origin reads as a discarded window's do)
  let gone = false;
  // …and whether, gone, its realm is the next document's — a page's that left its browsing context group, whose realm the
  // page's next document is, the old one's code acting as that realm's (`realmHooks.evictWindowProxy`'s `succeeded`).
  let succeeded = false;
  const sameOriginDomain = () => {
    if (gone) return memoResult;
    const cur = documentOrigin(), domains = dom.domainWrites[0];
    if (memoOrigin !== cur || memoDomains !== domains) {
      memoResult = dom.sameOriginDomainRealm(targetId);
      memoOrigin = cur;
      memoDomains = domains;
    }
    return memoResult;
  };
  // The proxy's target is no window but an object of its own, as HTML's WindowProxy is no JS Proxy of one: a window's
  // [LegacyUnforgeable] members are non-configurable, which a Proxy of it could neither hide cross-origin (`'document'
  // in frame` false) nor report configurable, as a WindowProxy does ([[GetOwnProperty]]) — the target holds only what
  // was defined non-configurable through the proxy, which its invariants then ask of it.
  // Observer-relative IDENTITY for a window the target names (`parent`, `top`, `opener`, a child frame): that window as
  // THIS realm sees it — its own window `globalThis` itself (`frames[0].parent === window`, a cross-origin child's
  // `parent` read from its actual parent, event.source / opener reply patterns), another realm's window this realm's
  // WindowProxy of it — where the target's resolution is the TARGET realm's object, no object of this realm's. (Each is
  // one of the CrossOriginProperties, so this bypasses nothing the SOP gate below would have blocked.) A window no realm
  // is found for any more — its realm disposed, its frame removed — is the proxy this realm had of it, or, having had none,
  // the object the target has for it.
  const seenHere = (inner) => {
    const innerRaw = rawWindowOf(inner);
    if (innerRaw === globalThis) return globalThis;
    if (innerRaw == null) return inner;
    const realm = realmOfGlobal(innerRaw);
    return (realm !== null ? frameWindowProxyFor(realm) : __winProxyByGlobal.get(innerRaw)) || inner;
  };
  // …and so a window that is the value of any property of a same-origin target (`opener.w`, a pop-up kept by the page that
  // opened it), as it is read — and as it is written, the target realm's own of it, which that realm's scripts then read
  // with no WindowProxy between: HTML has one WindowProxy of a browsing context, whichever realm holds it.
  const readHere = (value) => (isWindow(value) ? seenHere(value) : value);
  const heldThere = (value) => (isWindow(value) ? hooksOf(raw)?.windowOf?.(rawWindowOf(value)) ?? value : value);
  // The window the target names — cross-origin as its IDL getter has it, not a property its page set in its place
  // (`opener` is replaceable): `windowSteps` (window.js), its realm's own.
  const named = (prop) => {
    let inner;
    try { inner = sameOriginDomain() ? reflectGet(raw, prop, raw) : hooksOf(raw).windowSteps[`get_${prop}`](raw); } catch (_) {}
    return seenHere(inner);
  };
  // …and its child frames by index (HTML's WindowProxy [[GetOwnProperty]]: the index-th child navigable's WindowProxy
  // of its active document, else none) — its document's child navigables, the engine's, which its realm answers
  // (dom-nodes.js `childNavigableWindow`), never a property of its global's, which its page may have defined (an object of
  // another origin's handed over by index): undefined for an index naming none.
  const childFrame = (prop) => {
    let inner = null;
    try { inner = hooksOf(raw).childNavigableWindow(+prop); } catch (_) {}
    return inner === null ? undefined : seenHere(inner);
  };
  // …and its document-tree child navigables by target name (HTML's WindowProxy [[GetOwnProperty]] step 5), likewise.
  const namedFrame = (prop) => {
    let inner = null;
    try { inner = hooksOf(raw).childNavigableNamed(prop); } catch (_) {}
    return inner === null ? undefined : seenHere(inner);
  };
  // HTML's WindowProxy [[GetOwnProperty]] across origins: a child frame by index its WindowProxy, enumerable; then the
  // CrossOriginProperties — each a function of this realm's, made once for the proxy, the target's own never, nor what its
  // page put in their place — a child frame by its name, and the fallback keys, `then` among them where no frame has
  // that name; a SecurityError for anything else.
  const crossOriginMember = crossOriginWindowDescriptors(pmsg);
  const crossOriginProperty = (prop) => {
    if (isArrayIndex(prop)) {
      const child = childFrame(prop);
      if (child !== undefined) return { __proto__: null, value: child, writable: false, enumerable: true, configurable: true };
    } else if (typeof prop === 'string' && CROSS_ORIGIN_WINDOW_PROPERTIES.has(prop)) {
      return crossOriginMember(prop);
    } else {
      const child = typeof prop === 'string' ? namedFrame(prop) : undefined;
      if (child !== undefined) return { __proto__: null, value: child, writable: false, enumerable: false, configurable: true };
      if (isCrossOriginFallback(prop)) return protoless({ ...FALLBACK_DESCRIPTOR });
    }
    throw crossOriginSecurityError();
  };
  // The window used is the navigable's active document's: one between two documents, no build coming for the next (a
  // frame built when it is next touched), has it made now, as its container's `contentWindow` read would — its
  // container's document's realm's to make, which retargets this proxy over it (`realmHooks.retargetWindowProxy`).
  const live = () => {
    if (dom.parkedNavigables[0] === 0) return;
    const parent = dom.parkedNavigableRealm(targetId);
    if (parent < 0) return;
    try { hooksOf(realmGlobalOf(parent)).makeParkedFrame(targetId); } catch (_) {}
  };
  // A property defined non-configurable through the proxy is held by its target, whose invariants then ask for it — the
  // window's own while the window is the one it was defined on. Over the next window, which HTML's WindowProxy reports
  // without it (a willful violation of the invariants, tc39/ecma262#672, which no JS Proxy can commit), it is the
  // target's still: those of a window gone (`stale`), answered from the target as they were defined — a bounded gap,
  // where a trap of the proxy would otherwise throw on every use of it.
  let stale = null;
  const shadow = {};
  p = new Proxy(shadow, { __proto__: null,
    get(t, prop, receiver) {
      live();
      if (stale !== null && stale.has(prop)) return reflectGet(t, prop, p);
      // (…an object inheriting from the proxy, or `Reflect.get`'s: a getter's `this` is that — HTML's [[Get]] hands on the
      // receiver — which is no window)
      if (receiver !== p && !gone) {
        if (sameOriginDomain()) return readHere(reflectGet(raw, prop, receiver));
        const own = crossOriginProperty(prop);
        return own.get ? reflectApply(own.get, receiver, NO_ARGUMENTS) : own.value;
      }
      if (prop === 'postMessage') return pmsg;
      if (prop === 'window' || prop === 'self') return p;
      // (…a window whose browsing context is gone: `closed`, and none of the windows it had — HTML's getters, its own
      // window no more to ask)
      if (gone && (prop === 'closed' || prop === 'parent' || prop === 'top' || prop === 'opener')) return GONE_WINDOW[prop](p);
      // (…and, its realm another document's now — a page's that left its browsing context group, the realm's global the
      // next document's — none of that one's reached through it: its CrossOriginProperties a window's gone, and no other)
      if (succeeded) {
        if (!CROSS_ORIGIN_WINDOW_PROPERTIES.has(prop)) return undefined;
        const own = crossOriginMember(prop);
        return own.get ? reflectApply(own.get, p, NO_ARGUMENTS) : own.value;
      }
      if (prop === 'parent' || prop === 'top' || prop === 'opener') return named(prop);
      const same = sameOriginDomain();
      // (…`globalThis`, the realm's global `this` value, the WindowProxy too — but what its page put in its place)
      if (same && prop === 'globalThis') {
        const own = reflectGet(raw, 'globalThis', raw);
        return own === raw ? p : readHere(own);
      }
      if (isArrayIndex(prop)) {
        return same ? childFrame(prop) : crossOriginProperty(prop).value;
      }
      // (…noted as had by this realm)
      if (same && prop === 'location') return realmHooks.locationOf(raw);
      // (…`frames` the WindowProxy itself, as its getter has it — not the target realm's own indexable stand-in for its
      // global, whose frames would be that realm's objects, `w.frames[0] !== w[0]` — but a value its page put in its
      // place, a [Replaceable] attribute's, same origin)
      if (prop === 'frames') {
        const own = same ? objectGetOwnPropertyDescriptor(raw, 'frames') : undefined;
        return own && 'value' in own ? readHere(own.value) : p;
      }
      if (same) return readHere(reflectGet(raw, prop, raw));   // getters/methods resolve against the real window
      // (…HTML's CrossOriginGet)
      const own = crossOriginProperty(prop);
      return own.get ? reflectApply(own.get, p, NO_ARGUMENTS) : own.value;
    },
    // (…a setter that throws throws to the assigner: `frame.contentWindow.location = 'http://foo:-80/'` is a SyntaxError
    // in the frame's realm, as `location.href = …` is). Cross-origin only `location` is settable (HTML CrossOriginSet),
    // as a cross-origin Location's `href` is — resolved against the caller's document, a javascript: URL navigating
    // nowhere; anything else is a SecurityError, as deleting anything is ([[Delete]]).
    // (…the engine's native operation, as a [[Set]] of a legacy platform object is: a same-origin `location` write is
    // the Window's [PutForwards] setter's, made by the script that wrote it — the incumbent, handed on to the target
    // realm's setter (`setLocationBy`) — whichever realm this proxy is of, a WindowProxy handed to another realm too. An
    // object that inherits from the proxy is written to itself: its own property, or a setter's `this`.)
    set: dom.incumbentOperation(function (incumbent, t, prop, val, receiver) {
      live();
      if (stale !== null && stale.has(prop)) return reflectSet(t, prop, val);
      if (succeeded) return true;
      if (sameOriginDomain()) {
        if (receiver !== p) return reflectSet(raw, prop, val, receiver);
        // (…its [[SetPrototypeOf]] the proxy's, which refuses another, where the window's own would take it)
        if (prop === '__proto__') return reflectSet(raw, prop, val, p);
        if (prop !== 'location') return reflectSet(raw, prop, heldThere(val), raw);
        hooksOf(raw).setLocationBy(val, incumbent);
        return true;
      }
      if (prop !== 'location') throw crossOriginSecurityError();
      windowPutLocation(receiver, val, incumbent);
      return true;
    }, 'set', 4),
    // `[[Has]]` / `[[OwnPropertyKeys]]` / `[[GetOwnProperty]]` are SOP-gated cross-origin so the
    // same-origin surface (`'document' in frame`, `Object.keys(frame)`, a descriptor probe) doesn't
    // leak: `in` reports absent (false); a direct descriptor probe throws SecurityError, matching
    // browsers. A descriptor reported is configurable, as a WindowProxy's is, but for what the
    // target holds.
    has(_t, prop) {
      live();
      if (stale !== null && stale.has(prop)) return true;
      if (sameOriginDomain()) return reflectHas(raw, prop);
      // (…cross-origin, HTML's [[HasProperty]] by its [[GetOwnProperty]]: `'document' in frame` throws, as Chrome and Firefox
      // do)
      return crossOriginProperty(prop) !== undefined;
    },
    deleteProperty(_t, prop) {
      live();
      if (stale !== null && stale.has(prop)) return false;
      if (!sameOriginDomain()) throw crossOriginSecurityError();
      return reflectDeleteProperty(raw, prop);
    },
    // (…and [[DefineOwnProperty]] likewise, HTML's WindowProxy: a cross-origin one defines nothing)
    defineProperty(t, prop, desc) {
      desc = protoless(desc);
      live();
      if (stale !== null && stale.has(prop)) return reflectDefineProperty(t, prop, desc);
      if (!sameOriginDomain()) throw crossOriginSecurityError();
      const defined = reflectDefineProperty(raw, prop, isWindow(desc.value) ? { ...desc, __proto__: null, value: heldThere(desc.value) } : desc);
      if (isWindow(desc.value)) desc.value = seenHere(desc.value);
      if (defined && desc.configurable === false) reflectDefineProperty(t, prop, desc);
      return defined;
    },
    getOwnPropertyDescriptor(t, prop) {
      live();
      if (stale !== null && stale.has(prop)) return protoless(reflectGetOwnPropertyDescriptor(t, prop));
      if (!sameOriginDomain() && !reflectGetOwnPropertyDescriptor(t, prop)) return crossOriginProperty(prop);
      if (isArrayIndex(prop)) {
        const child = childFrame(prop);
        return child && { __proto__: null, value: child, writable: false, enumerable: true, configurable: true };
      }
      const d = reflectGetOwnPropertyDescriptor(raw, prop);
      if (d && !d.configurable && !reflectGetOwnPropertyDescriptor(t, prop)) d.configurable = true;
      // (…`globalThis` the WindowProxy, as the `get` trap has it)
      if (d && prop === 'globalThis' && d.value === raw) d.value = p;
      else if (d && isWindow(d.value)) d.value = seenHere(d.value);
      return protoless(d);
    },
    // (…cross-origin, HTML's CrossOriginOwnPropertyKeys: its child frames' indices, the CrossOriginProperties' names and
    // the fallback keys — none of the driver's own)
    ownKeys(t) {
      live();
      const indices = newList();
      for (let i = 0; childFrame(String(i)) !== undefined; i++) listPush(indices, String(i));
      if (sameOriginDomain()) {
        return membersOf(new InternalSet(listConcat(indices, reflectOwnKeys(raw), stale === null ? pageList() : membersOf(stale))));
      }
      return membersOf(new InternalSet(listConcat(
        indices,
        membersOf(CROSS_ORIGIN_WINDOW_PROPERTIES),
        'then',
        membersOf(CROSS_ORIGIN_FALLBACK_SYMBOLS),
        reflectOwnKeys(t)
      )));
    },
    getPrototypeOf()                  { live(); return sameOriginDomain() ? reflectGetPrototypeOf(raw) : null; },
    // (…HTML's WindowProxy [[SetPrototypeOf]], SetImmutablePrototype: true for the prototype it has — null cross-origin —
    // and false for any other)
    setPrototypeOf(_t, proto)         { return proto === reflectGetPrototypeOf(p); },
    preventExtensions()               { return false; }
  });
  __winProxyByTarget.set(targetId, p);
  __winProxyByGlobal.set(raw, p);
  // (…the window it is of, as any realm's code unwraps it — engine.js `rawWindowOf`: through no trap, by no name)
  markWindowProxy(p, () => {
    live();
    return succeeded ? NO_WINDOW : raw;
  });
  __winProxyPost.set(p, postSteps);
  // (…or, `id` null, its window gone: `gone`)
  __winProxyRetarget.set(p, (id, global, successor) => {
    if (id === null) {
      sameOriginDomain();
      gone = true;
      succeeded = successor === true;
      return;
    }
    targetId = id; raw = global; memoOrigin = null;
    const held = reflectOwnKeys(shadow);
    if (held.length) stale = new InternalSet(held);
  });
  return p;
}
realmHooks.frameWindowProxyFor = frameWindowProxyFor;
// A frame realm's `parent` and `top`, as the host makes it (v8_runtime.rb `create_frame_realm`), before its scripts run:
// THIS realm's WindowProxies of the realm `parentId` that owns its iframe and of that one's top — `top` propagating up
// the chain, the main realm's its own — so a nested frame reaches its true parent, `e.source === parent` holds, and a
// frame's `parent.postMessage(…)` names its sender.
hostSteps.setParentRealm = (parentId) => {
  const parentWin = hostNamespace.contextGlobal(parentId);
  if (!parentWin) return;
  const topRaw = rawWindowOf(topOf(parentWin) || parentWin);
  realmHooks.parent = frameWindowProxyFor(hostNamespace.contextOf(parentWin)) || parentWin;
  realmHooks.top    = frameWindowProxyFor(hostNamespace.contextOf(topRaw)) || topRaw;
};
// Drop a disposed realm's cached WindowProxy (and unpin its raw global) so it doesn't linger after its window is gone —
// in every realm, as the host disposes the realm (`dispose_frame_realm`), or destroys a navigable between two documents.
// Cheap; no-op if not cached here.
// (…the proxy a script still holds answering as a WindowProxy of a browsing context gone: `gone` above)
// (…`successor` where its realm is another document's from now on: a page's that left its browsing context group)
realmHooks.evictWindowProxy = function (targetRealmId, successor = false) {
  const p = __winProxyByTarget.get(targetRealmId);
  if (!p) return;
  __winProxyByTarget.delete(targetRealmId);
  if (successor) __winProxyByGlobal.delete(rawWindowOf(p));
  __winProxyRetarget.get(p)(null, null, successor);
};
// …and THIS realm's proxy for a window whose navigable went on to another document — realm `oldId`'s, now realm
// `newId`'s — the same object over the new one (HTML: a browsing context's WindowProxy is one however its active
// document changes): `window.open()`'s `w` the window its navigation made, `e.source` of a message from that one `w`.
realmHooks.retargetWindowProxy = function (oldId, newId) {
  const p = __winProxyByTarget.get(oldId);
  if (!p) return;
  let global;
  try { global = hostNamespace.contextGlobal(newId); } catch (_) { return; }
  if (!global) return;
  __winProxyByTarget.delete(oldId);
  __winProxyByTarget.set(newId, p);
  __winProxyByGlobal.set(global, p);
  __winProxyRetarget.get(p)(newId, global);
};
// …and both in each of realms `realms` — the host's list of every live one, any of which may hold a proxy of the window —
// in one crossing however many there are: host steps, each realm's own step reached by its hooks (`hooksOf`).
const inRealms = (realms, name, a, b) => {
  for (let i = 0; i < realms.length; i++) {
    try { hooksOf(realmGlobalOf(realms[i]))?.[name](a, b); } catch (_) {}
  }
};
hostSteps.evictWindowProxies = (realms, id, successor) => inRealms(realms, 'evictWindowProxy', id, successor);
hostSteps.retargetWindowProxies = (realms, from, to) => inRealms(realms, 'retargetWindowProxy', from, to);
// …and those of the navigables destroyed between two documents since last asked (navigables.rs `lost`).
hostSteps.evictLostWindowProxies = (realms) => {
  const lost = dom.takeLostNavigables();
  for (let i = 0; i < lost.length; i++) inRealms(realms, 'evictWindowProxy', lost[i], false);
};
// True iff this is a multi-realm page (owns child realms, or is itself a frame) —
// the only case where cross-realm WindowProxy retargeting can apply. Lets the hot
// single-realm dispatch / composedPath paths short-circuit (rule 3). Property
// reads only (no native crossing).
realmHooks.multiRealm = function () {
  return (dom !== undefined && dom.childFrames[0] !== 0) ||
         realmNested();
};
// Whether a service worker may control a navigation of this realm's own navigable — the engine's (navigables.rs
// `sw_may_control_navigation`: a secure context by its top-level creation URL, no origin a sandbox makes opaque) —
// which the host asks of a frame's reload, traversal and self-navigation.
hostSteps.swMayControlNavigation = () => dom.swMayControlNavigation(null);
// The entry realm — the realm of the event listener currently running, which the dispatch paths enter (events.js
// `invokeEntries`), or of the script the host runs — so `composedPath()` (which runs in the EVENT's realm) can present
// the window entry as that realm's WindowProxy: the engine's, the isolate's one (navigables.rs `listenerRealm`), undefined
// for none.
realmHooks.getActiveListenerRealm = function () {
  const realm = dom.listenerRealm();
  return realm < 0 ? undefined : realm;
};
// Map a window global to the active-listener realm's WindowProxy (for
// composedPath / any post-dispatch window-in-path read). No-op same-realm.
realmHooks.retargetWindow = function (win) {
  if (!win) return win;
  const obsId = realmHooks.getActiveListenerRealm();
  if (obsId == null) return win;
  let winId; try { winId = hostNamespace.contextOf(win); } catch (_) { return win; }
  if (obsId === winId) return win;
  const obs = realmGlobalOf(obsId);
  const proxyFor = obs && hooksOf(obs)?.frameWindowProxyFor;
  if (proxyFor) {
    try { return proxyFor(winId) || win; } catch (_) {}
  }
  return win;
};
// A realm's document's origin, and its origin's key — the engine's, whichever realm's (realm_location.rs `realmOrigin`,
// `realmOriginKey`): '' for a realm dropped.
const realmOrigin = (realmId) => (realmId == null ? '' : dom.realmOrigin(realmId));
const realmOriginKey = (realmId) => (realmId == null ? '' : dom.realmOriginKey(realmId));
// Deliver a cross-realm same-page postMessage. Called (in the SENDER realm) by a
// WindowProxy's postMessage; routes into the TARGET realm so the payload is cloned
// there and the message task queued there with `event.source` = the target's own
// proxy for the sender.
// (…`realm` the global of the realm whose `postMessage` was called; `targetId` null for a window gone)
realmHooks.postMessageRealm = function (senderId, targetId, realm, message, targetOrigin, transfer) {
  const g = targetId === null ? null : realmGlobalOf(targetId);
  const tf = arrayIsArray(transfer) ? transfer : pageList();
  // StructuredSerializeWithTransfer in the SENDER realm, NOW (HTML transfers at post time, before the origin check can
  // discard a mis-targeted message): a value that cannot be serialized, or a transfer list that cannot be transferred,
  // throws a DataCloneError SYNCHRONOUSLY — the METHOD's realm's, never another origin's. The target reads it back
  // (realmHooks.deliverFrameMessage).
  let serialized;
  try { serialized = serializeWithTransfer(message, tf); }
  catch (e) { throw refusalInWordsOf(e, '', hooksOf(realm)?.domException); }
  const deliver = g && hooksOf(g)?.deliverFrameMessage;
  if (typeof deliver !== 'function') return discardSerialization(serialized);
  // HTML "window post message": the targetOrigin gates delivery (url_ops.rs `post_message_reaches`) — "*" always, "/"
  // a target same-origin with the SENDER, any other value one of the origin it names — matched by the origins' keys: an
  // opaque one same-origin with the windows that share it alone.
  const to = targetOrigin == null ? '*' : String(targetOrigin);
  const senderOrigin = realmOrigin(senderId), senderKey = realmOriginKey(senderId);
  if (dom.postMessageReaches(to, senderKey, realmOriginKey(targetId)) !== 1) return discardSerialization(serialized);
  // event.origin in the receiver is the SENDER's origin (not '').
  try {
    deliver(senderId, serialized, senderOrigin, senderKey);
  } catch (e) {
    discardSerialization(serialized);
    throw e;
  }
};
// A post to window `raw` — this realm's global or another's — as realm `incumbent`'s script made it, through the
// WindowProxy this realm holds of it (its `postMessage` steps, `__winProxyPost`): a member of this realm's Window called
// on it from another realm's script (window.js), whose incumbent its binding found. To this window itself, from another
// realm's script, the post is that realm's: its source and its origin.
// (…`realm` the global of the realm whose `postMessage` was called)
realmHooks.postMessageAs = function (raw, incumbent, realm, message, targetOrigin, transfer) {
  const proxy = frameWindowProxyFor(hostNamespace.contextOf(raw));
  if (proxy !== globalThis) return __winProxyPost.get(proxy)(incumbent, realm, message, targetOrigin, transfer);
  validatePostMessageTargetOrigin(targetOrigin, realm);
  return realmHooks.postMessageRealm(incumbentRealm(incumbent), ownRealmId(), realm, message, targetOrigin, transfer);
};
// The realm of incumbent global `incumbent` — a live realm's by its context, a document's navigated away from (whose
// context is no live realm's) by the number its global still answers (`realmHooks.realmId`): the message is that document's,
// its origin its own, its source the WindowProxy of the navigable it was of (`realmHooks.deliverFrameMessage`), never the
// realm whose WindowProxy it was posted through.
function incumbentRealm(incumbent) {
  const live = hostNamespace.contextOf(incumbent);
  if (live != null) return live;
  try { return hooksOf(incumbent).realmId(); } catch (_) { return null; }
}
// Runs in the TARGET realm: the message the sender serialized read back (`readMessage`), and its event task queued, its
// source this realm's proxy for the sender — a task that runs no event once its window's browsing context is discarded
// (a window whose close task ran first: HTML's tasks of a document not fully active are not runnable).
realmHooks.deliverFrameMessage = function (senderId, serialized, senderOrigin, senderKey) {
  const { data, ports, failed } = readMessage(serialized);
  queueTask(() => {
    if (isDiscarded()) return;
    // (…the WindowProxy of the navigable the sender's document was of, which answers for the document it is at now —
    // one navigated away from posting through a function kept of it; null where that navigable is gone)
    let source = null;
    const now = dom.realmNow(senderId);
    try { if (now >= 0) source = frameWindowProxyFor(now); } catch (_) {}
    try {
      dispatchWithOnHandler(globalThis, createMessageEvent(failed ? 'messageerror' : 'message', {
        data, origin: senderOrigin || '', originKey: senderKey, source, lastEventId: '', ports
      }));
    } catch (_) {}
  });
};

// Re-create `e` as a TypeError of realm `g` when it is a TypeError not already
// belonging to `g`. WebIDL "invoke a callback function" runs with the callback's
// [[Realm]] current, so a TypeError it raises (non-callable operation, revoked
// Proxy) is of THAT realm — but we can't switch V8's active realm from JS, so the
// caught error is in the wrong realm. Rebuilding it under `g.TypeError` makes
// cross-realm `error.constructor === g.TypeError` / `instanceof g.TypeError`
// hold. ONLY TypeErrors are rebuilt: a filter/listener that throws a DOMException
// or a custom error must propagate UNCHANGED (rebuilding would erase its type).
function realmizeError(g, e) {
  try {
    if (g && e && e.name === 'TypeError' && typeof g.TypeError === 'function' && !(e instanceof g.TypeError)) {
      return new g.TypeError(e.message != null ? String(e.message) : String(e));
    }
  } catch (_) {}
  return e;
}

// "Report the exception" for a CALLBACK that threw (timer / microtask /
// animation frame / observer). Per WebIDL "invoke a callback function", the exception is reported
// on the callback's [[Realm]] global — NOT the realm that scheduled it. We fire
// that realm's OWN report-the-exception (so its ErrorEvent + window.onerror run in
// the right global) — its platform's, not a `reportError` its page replaced.
// Same-realm / no realm support → the local `reportError`.
export function reportCallbackError(cb, e, here = false) {
  const g = (typeof cb === 'function') ? globalOfAnchor(cb) : null;
  const report = g && hooksOf(g)?.reportError;
  if (typeof report === 'function') {
    try { report(e, cb, here); return; } catch (_) {}
  }
  reportError(e, cb, here);
}
realmHooks.reportCallbackError = reportCallbackError;

// "Report the exception" for an EVENT LISTENER invocation that failed — a
// missing/non-callable `handleEvent` or a throw from the call. Like
// realmHooks.reportCallbackError, but ALSO re-creates the error in the listener
// realm so `error.constructor === otherRealm.TypeError` holds. `anchor` is the
// listener object/function (the callback realm), distinct from the thrown
// error's realm (e.g. a same-realm revoked Proxy used as a cross-realm
// listener's handleEvent). Same-realm → identical to reportError.
// (…`cb` the function it called, where it got one: the listener's `handleEvent` for an object)
realmHooks.reportListenerError = function (anchor, e, cb = anchor) {
  const g = globalOfAnchor(anchor);
  const report = g && hooksOf(g)?.reportError;
  if (typeof report === 'function') {
    try { report(realmizeError(g, e), cb); return; } catch (_) {}
  }
  reportError(e, cb);
};

// Realm-correct an exception that PROPAGATES to the caller rather than being
// reported — a NodeFilter `acceptNode` failure in TreeWalker / NodeIterator,
// where `assert_throws_js(otherRealm.TypeError, …)` checks the thrown error's
// realm. Returns the error re-created in `anchor`'s realm (or `e` unchanged
// same-realm). The caller throws the result.
realmHooks.realmizeCallbackError = function (anchor, e) {
  return realmizeError(globalOfAnchor(anchor), e);
};

// A MessagePort's message (HTML §9.4.4 "message port post message steps"): StructuredSerializeWithTransfer at post
// time — an uncloneable message (a DOM node, the global, a function, a non-transferred transferable) throws
// DataCloneError synchronously, each listed transferable is MOVED (a port onto a fresh entangled one delivered in
// `ports`, an ArrayBuffer detached) — and the peer reads it back in its own realm (message-port.js `acceptSerialized`,
// `readMessage`): a distinct clone of that realm's, or a `messageerror` where it cannot be read back there. The port
// it is posted through is no transferable of its own message. A remote port's goes serialized through the host to the
// other end of its channel.
function postPortMessage(port, message, transfer) {
  const tf = transferListFrom(transfer);
  if (listIndexOf(tf, port) !== -1) throw dataCloneError('The source port could not be transferred.');
  if (postRemote(port, message, tf)) return;
  const serialized = serializeWithTransfer(message, tf);
  const peer = peerOf(port);
  if (peer) acceptSerialized(peer, serialized);
  else discardSerialization(serialized);
}
installPorts(postPortMessage);

// Whether this realm's window has transient activation, unconsumed: the host's, as a window this one navigates begins
// its navigation (`source_activated?`).
hostSteps.sourceActivation = () => dom.sourceActivation(-1);
// The new window this realm's document opens for a hyperlink followed or a form submitted, as the host is to make it
// (navigables.rs `newWindow`: its `opener`, `name` and `sandbox`).
hostSteps.newWindow = (url, name, opener) => dom.newWindow(url, name, opener);

// `window.open(url, name, features)` opens (or, by name, reuses) a real
// auxiliary window via the Driver and returns a proxy for it (null if the
// host can't open one, e.g. no Driver).
// (The Window's, window.js, which converted its arguments: `url` a USVString, `name` the target, '_blank' unsaid,
// `features` a DOMString.)
// With `noopener` — or `noreferrer`, which implies it, and sends no Referer — the window it opens is no auxiliary one:
// it has no opener, its about:blank a new opaque origin, and the call returns null (HTML window open steps 15-17).
export function openWindow(url, name, features = '') {
  return windowOpenSteps(url, name, features);
}
// The window of raw global `raw` as this realm has it: its own global, or its WindowProxy of that realm's — what another
// realm's `open` answers this realm's script with (window.js `openOperation`).
realmHooks.windowOf = (raw) => {
  if (raw === globalThis) return globalThis;
  const realm = realmOfGlobal(raw);
  return realm === null ? __winProxyByGlobal.get(raw) ?? null : frameWindowProxyFor(realm);
};
// …for a hyperlink to a javascript: URL whose target chooses another navigable too (dom-nodes.js `followHyperlink`),
// which imports nothing of this module.
realmHooks.windowOpenSteps = (url, name, features) => windowOpenSteps(url, name, features);
function windowOpenSteps(url, name, features) {
  // HTML "window open steps" step 5: a NON-empty url parsed against the entry settings object's API base URL once, the
  // navigation taking the URL it parsed to; a parse FAILURE a SyntaxError DOMException, synchronously. An empty url
  // opens about:blank (no parse). (…the entry realm another one's where its script calls this window's `open`:
  // `frame.contentWindow.open('next')` opens the caller's `next`, referred by the caller's document)
  let u = url;
  const entry = dom.entryRealm(), source = entry >= 0 && realmGlobalOf(entry) ? entry : dom.realmId;
  if (url !== '') {
    u = parseURL(url, source === dom.realmId ? apiBaseURL() : documentBaseURL(realmGlobalOf(source).document))?.href;
    if (u === undefined) {
      throw new DOMException(
        "Failed to execute 'open' on 'Window': Unable to open a window with invalid URL '" + url + "'.", 'SyntaxError');
    }
  }
  // The rest of the steps the engine's (navigables.rs `windowOpen`): the features tokenized, and the navigable its
  // target chooses (HTML "the rules for choosing a navigable"; an empty target `_blank`, where a link's empty target is
  // its own browsing context) — this window's own, navigated as its location is, its own proxy returned (where the
  // 3-argument `document.open(url, name, features)` lands too) — another navigable, navigated as its own location
  // would be (a javascript: URL, a fragment, a frame's, a window's — this document its initiator) and its window
  // returned — this realm's `top` or `parent`, a frame's the one its container's realm hands out (as `frames[name]`
  // there is: one WindowProxy per realm, not per navigable), another window's — none where this document's sandbox
  // does not let it navigate it, or it is not fully active; nor a new one its sandbox refuses (no `allow-popups`) or the
  // pop-up blocker does (no transient activation); else a new window, as the engine says the host is to make it.
  const steps = dom.windowOpen(u, name, features);
  switch (steps.route) {
    case 'own':
      // (…navigated with history handling "auto" — a new entry, even as its document loads, where a `location.href` set
      // replaces it — a `javascript:` URL run in THIS global)
      if (u !== '') dom.navigateByOpen(u, source);
      return steps.silent ? null : globalThis;
    case 'navigable': {
      const at = steps.realm, container = steps.container;
      // (…a frame with no document yet made one now)
      const chosen = steps.window === 'top' ? globalThis.top : steps.window === 'parent' ? globalThis.parent
        : steps.window === 'window' ? frameWindowProxyFor(at) : container.contentWindow;
      const realm = at >= 0 ? at : container ? frameRealmOf(container) ?? -1 : -1;
      if (u !== '' && realm >= 0) engineOf(realmGlobalOf(realm)).navigateByOpen(u, source);
      return steps.silent ? null : chosen;
    }
    case 'forbidden':
      logAncestorRefused(u);
      return steps.window === 'top' && !steps.silent ? globalThis.top : null;
    case 'refused':
      logPopupRefused(u || 'about:blank');
      return null;
    case 'blocked':
      logPopupBlocked(u || 'about:blank');
      return null;
    case 'new':
      return openNewWindow(u, steps.made, source);
    default:
      return null;
  }
}
// …a new one: the host's to make, as the steps say (`made`, navigables.rs `windowOpen`: the window, the URL it opens
// at, the base URL its about:blank takes, its navigation's Referer, its size, the activation it was chosen with) — a
// window of this browsing context group a realm of this isolate (Driver#open_aux_window), by its number, its
// WindowProxy this realm's, as a frame's `contentWindow` is: `popup.document` a real Document, its listeners and
// callbacks its own — none for one opened without its opener, a browsing context group of its own: no number, and no
// WindowProxy returned. Its navigation's initiator the document of realm `source`, the entry one.
function openNewWindow(u, made, source) {
  const fn = hostObject.windowOpen;
  if (typeof fn !== 'function') return null;
  // (…the OPENER's realm id, so a same-isolate window realm can wire window.opener to a WindowProxy for it: 0 the main
  // realm, a valid opener — distinct from "no opener")
  const realm = fn(realmHooks.realmId(), made, source);
  if (typeof realm !== 'number') return null;
  // (…the system focus its, as a window manager gives it to a window a user's gesture opened, and a `javascript:` URL's
  // script run in it where the engine says so: focus_update.rs `windowOpened`)
  if (dom.windowOpened(realm, made.activated, u)) engineOf(realmGlobalOf(realm)).runJavascriptURL(u, realmHooks.realmId());
  return frameWindowProxyFor(realm);
}

// A `Window.postMessage` call's targetOrigin validated (HTML "window post message steps" 2): `*` (any) and `/` (same
// origin) are special; any other value must parse as an absolute URL, else the call is a SyntaxError, minted in the realm
// of global `realm`, whose `postMessage` was called.
// Shared by the same-realm self-post and the cross-realm WindowProxy post so both reject a bad origin synchronously in
// the sender.
function validatePostMessageTargetOrigin(to, realm) {
  if (dom.postMessageTarget(to) === null) {
    throw new (hooksOf(realm)?.domException || DOMException)(
      "Failed to execute 'postMessage' on 'Window': Invalid target origin '" + to + "' in a call to 'postMessage'.", 'SyntaxError');
  }
}
// A same-realm self-post (`window.postMessage(x)` — the Window's, window.js, which converted the arguments and took
// `targetOrigin` / `transfer` out of the options): serialized (DataCloneError for what cannot be, a transferred
// MessagePort delivered in `event.ports` as its moved counterpart), then the target origin validated (SyntaxError) —
// browsers' order. The targetOrigin gates delivery exactly as it does cross-realm (realmHooks.postMessageRealm): sender and
// target are the SAME window here, so "*" always delivers, "/" and any explicit origin require it to equal THIS
// window's origin, else the message is silently dropped — its serialization let go of unread, the ports it moved closed,
// a stream's too. One that cannot be read back is a `messageerror`, as a frame's is (`deliverFrameMessage`). And
// event.origin is this window's own origin (a same-window post is same-origin), never ''.
export function postMessageToSelf(realm, message, targetOrigin, transfer) {
  // (…the target origin parsed before the message is serialized — HTML "window post message steps" 4 before 6, as a
  // frame's does: a malformed one a SyntaxError whatever the message is)
  validatePostMessageTargetOrigin(targetOrigin, realm);
  let serialized;
  try { serialized = serializeWithTransfer(message, transfer); }
  catch (e) { throw realm === globalThis ? e : refusalInWordsOf(e, '', hooksOf(realm)?.domException); }
  const myOrigin = documentOrigin(), myKey = realmHooks.originKey();
  if (dom.postMessageReaches(targetOrigin, myKey, myKey) !== 1) return discardSerialization(serialized);
  const { data, ports, failed } = readMessage(serialized);
  queueTask(() => {
    try {
      dispatchWithOnHandler(globalThis, createMessageEvent(failed ? 'messageerror' : 'message', {
        data, origin: myOrigin, originKey: myKey, source: globalThis, lastEventId: '', ports
      }));
    } catch (_) {}
  }, 0);
}

// Fire `pageswap` where it goes on to another document, `pagehide`, its document hidden, then `unload` on THIS window — HTML "unload a document": the teardown a
// navigating or removed frame's document, or the page's, dispatches before its realm dies (dom-nodes.js
// `tearDown`, whose walk raises its unload counter around it). Self-gates on any handler being present, like
// beforeunload, so a handler-less teardown pays only the property reads. `pagehide.persisted` is false (no bfcache
// model). The primary consumers are `fetch(…, {keepalive})` and `sendBeacon` issued from these handlers (the
// keepalive WPT family), dispatched synchronously inside the handler, before the realm is neutered.
// (…`pagehide` and the hiding whether or not its page was showing, over HTML's text on purpose — "If oldDocument's page
// showing is true: … Fire a page transition event named pagehide", page showing being "initially false" and set as its
// load is over: Chrome and Firefox fire them of an initial about:blank and of a document left before its load too, as it is
// navigated away from or its window closes, measured 2026-12-24)
// …and nothing more once a handler has removed the frame it is in, or one that is in (Chrome 159 and Firefox 162).
realmHooks.fireWindowUnload = function () {
  const container = realmHooks.frameContainer;
  const shown = () => dom.documentFullyActive() && (!container || isConnected(container));
  const wasShown = shown();
  const gone = () => wasShown && !shown();
  dom.pageHiding(true);
  realmHooks.firePageSwap();
  if (gone()) return void dom.pageHiding(false);
  const pagehide = listenersOf(globalThis)?.pagehide;
  if (pagehide && pagehide.length) firePageTransitionEvent('pagehide', globalThis);
  if (!gone()) realmHooks.hideDocument();
  dom.pageHiding(false);
  if (gone()) return;
  const unload = listenersOf(globalThis)?.unload;
  if (unload && unload.length) {
    const event = new Event('unload');
    // (…its target the document: HTML's legacy target override flag)
    eventState(event).legacyTargetOverride = true;
    dispatchWithOnHandler(globalThis, event);
  }
};

// HTML "reveal" this realm's document, its first rendering update's first step (timers.rs `RENDER_REVEAL`): `pagereveal`
// at its window, an event made only for a page that listens for it — and the view transition it goes on with, if any,
// activated once that is fired.
realmHooks.revealDocument = function () {
  const viewTransition = realmHooks.viewTransitions.inbound();
  const pagereveal = listenersOf(globalThis)?.pagereveal;
  if (pagereveal && pagereveal.length) dispatchWithOnHandler(globalThis, new PageRevealEvent('pagereveal', { __proto__: null, viewTransition }));
  if (viewTransition !== null) realmHooks.viewTransitions.reveal(viewTransition);
};

// Fire `beforeunload` on THIS window when it is being navigated away (a frame's
// document is about to be unloaded). Called by the frame-navigation / src-
// reassignment path BEFORE the realm is disposed, IN this realm (so window.event,
// the handler, and a custom toString all see this realm's globals). Gated on a
// listener being present to bound the blast radius (Turbo frame src swaps). The
// handler's value becomes the event's returnValue — coerced to a string while
// `window.event` is still the beforeunload event (the event handler processing
// algorithm, events.js; event-global-is-still-set-when-coercing-beforeunload-result).
// Whether the user is to be asked to confirm the unload (HTML "check if unloading is canceled"): the event canceled or
// given a return value, by a document with sticky activation that no sandbox keeps from showing modals — Chrome 157
// prompts then, and a traversal goes on only where the user confirms (measured 2026-11-19).
realmHooks.fireBeforeUnload = function () {
  const list = listenersOf(globalThis)?.beforeunload;
  if (!list || !list.length) return false;
  const event = createBeforeUnloadEvent('beforeunload', true);
  // (…its target the document, as `unload`'s: Chrome and Firefox, where HTML's "fire beforeunload" dispatches it at the
  // window with no such flag, measured 2026-12-24)
  eventState(event).legacyTargetOverride = true;
  dispatchWithOnHandler(globalThis, event);
  const state = eventState(event);
  return (state.canceled || state.returnValue !== '') && dom.userActivation(ACTIVATION_STICKY) && !sandboxed(SANDBOXED_MODALS);
};

