// `globalThis.location` proxy. Its URL components are the realm's
// document URL's, the engine's (realm_location.rs, read by `urlPart`),
// set anew as each document loads and by `updateLocation(url)`.
// Library code (jQuery 1.x feature
// detect, Turbo Drive) reads `.href` early so we need a non-throwing
// initial value at module-init time.
//
// `location.{href,pathname,hash,search} = X` plans a navigation of the
// page's document (navigation_plan.rs `planLocation`), which the host
// takes; `reload()` plans its reload (`planReload`).

import { engineWritten } from './mutation-observer.js';
import { fireEvent } from './dispatch.js';
import { setTargetHash } from './target.js';
import { FC_PENDING_BLOB, frameContentHeld, frameNavigationFinalized, setFrameContent } from './frame-nav.js';
import { frameRealmOf } from './handles.js';
import { domStringList } from './dom-string-list.js';
import { defineLocation } from './generated/bindings.js';
import { updateDocumentForHistoryStep } from './history.js';
import { makeSlots, ownRealm, registerInterface, slotsOf, objectCreate } from './webidl.js';
import { REALM as NATIVE_REALM, STATE_INITIAL_ABOUT_BLANK, hasState } from './native-query-shadow.js';
import { parseURL, schemeRoute } from './url-parse.js';
import { ROUTE_BLOB } from './constants.js';
import { documentEncoding, parseDocumentURL } from './base-url.js';
import { DOMException } from './dom-exception.js';
import { realmNested } from './realm-nesting.js';
import { nidOf } from './node-identity.js';
import {
  builtList, dom, engineOf, hooksOf, hostNamespace, hostObject, hostSteps, listPush, listSlice, newList,
  parentOf, rawWindowOf, realmGlobalOf, realmHooks, realmOfGlobal, stepsOf
} from './engine.js';
import { InternalSet, objectDefineProperty, objectGetPrototypeOf } from './intrinsics.js';

// A navigation of frame realm `realm`'s navigable — this one's for undefined — planned for the host, which takes it at
// the event loop's navigation turn (frame_navigation.rs `planFrameLocation`): one to a fragment of its document made at once, in its realm
// (HTML "navigate to a fragment").
import { PLANNED, PLANNED_FRAGMENT } from './generated/engine/frame_navigation.js';
// (…and whether a location navigation is planned: navigation_plan.rs `ownPlanned`)
import { OWN_LOCATION } from './generated/engine/navigation_plan.js';
import {
  PART_HREF, PART_PROTOCOL, PART_HOST, PART_HOSTNAME, PART_PORT, PART_PATHNAME, PART_SEARCH, PART_HASH, PART_ORIGIN
} from './generated/engine/url_ops.js';

// Per HTML spec, `window.location` is a single live object whose
// component getters reflect the current URL — assignments to
// `location.href = …` or pushState/replaceState updates are visible
// through any reference taken earlier. Ember's `HistoryLocation.init`
// caches `this.location = window.location` once, then reads
// `this.location.pathname` on every popstate/setURL; if each
// `updateLocation` created a brand-new object, that cached
// reference froze on the initial URL and Ember's history bookkeeping
// (`_previousURL`, `getURL()`) silently desynced from the real URL.
// So one persistent `location` reads the realm's URL — the engine's (realm_location.rs), by its parts' numbers
// (url_ops.rs `parts`) — afresh each time.
const URL_PARTS = {
  href: PART_HREF, protocol: PART_PROTOCOL, host: PART_HOST, hostname: PART_HOSTNAME, port: PART_PORT,
  pathname: PART_PATHNAME, search: PART_SEARCH, hash: PART_HASH, origin: PART_ORIGIN
};
// (…and a worker's WorkerLocation reads them so too: worker-globals.js)
export const urlPart = (part) => dom.locationPart(URL_PARTS[part]);
const currentHref = () => urlPart('href');
// A cross-document navigation. In a NESTED browsing context (a frame realm — its
// `top` is the parent, unlike the main realm whose `top` is itself) a
// `location` assignment must navigate THAT FRAME, not the top page: planned for the
// host (`planFrameNavigation`), which applies it by re-navigating the owning iframe at
// the event loop's navigation turn (so we never dispose the child realm while its own
// location setter is mid-flight). The main realm keeps the plain top navigation. `initiator` the realm whose
// document navigates it where that is another's (`navigateFrom`: `open()`'s), its Referer that document's.
// (…its source document's transient activation snapshotted as it begins — the document of realm `initiator`, else this
// one's: HTML's source snapshot params, which its request's user-activation (`Sec-Fetch-User`) is of — none for one no
// script began, a declarative refresh's)
function dispatchNav(resolved, replace, initiator, policy = '', activated = dom.sourceActivation(initiator ?? -1)) {
  const NS = hostNamespace;
  if (realmNested()) {
    const abs = resolved;
    // Navigating a frame to a blob: URL takes a reference to the blob NOW; the
    // page may revoke it before the deferred nav applies, so snapshot the bytes
    // into the owning iframe's navigation (frame-nav.js `FC_PENDING_BLOB`, consumed by
    // navigateFrameByRealm) — an earlier one's never consumed dropped first. A
    // blob's bytes live in its CREATING realm's local map (the host registry holds
    // only an existence marker unless workers exist), so resolve via the ancestor
    // realm chain — the navigator (an ancestor: parent/top, else self) holds them.
    // (…a URL its navigator — the realm whose document navigates it, else this one — may resolve: one of another storage
    // key none, a frame's navigation no top-level one (File API "obtain a blob object"), the frame then loading what a
    // URL that names no blob loads)
    if (schemeRoute(abs) === ROUTE_BLOB && realmHooks.frameContainer) {
      const fe = realmHooks.frameContainer;
      const navigator = initiator != null ? NS.contextGlobal(initiator) : globalThis;
      setFrameContent(fe, FC_PENDING_BLOB, null);
      if (navigator && !engineOf(navigator).blobUrlUsable(abs, hostObject.blobWindow())) {
        setFrameContent(fe, FC_PENDING_BLOB, { url: abs, bytes: new Uint8Array(0), contentType: 'text/html' });
      } else {
        for (let i = 0, list = [realmHooks.parent, realmHooks.top, globalThis]; i < list.length; i++) {
          const held = list[i];
          const w = rawWindowOf(held);
          const steps = w && stepsOf(w);
          if (steps) {
            steps.snapshotFrameNavBlob(fe, abs);
            if (frameContentHeld(fe, FC_PENDING_BLOB)) break;
          }
        }
      }
    }
    planFrameNavigation(undefined, abs, replace, initiator, policy, activated);
    return;
  }
  // A top-level document's — the page's, or a window's `window.open` made in this isolate, its own top — planned in its
  // realm's plan — superseding what it planned before — which the host takes as the task ends (`takeLocation`,
  // `takeWindowNavigations`).
  // (…a `blob:` URL's blob taken as the navigation begins, which a revoke after it does not take back — the plan holds it
  // for the host, which loads it as it navigates)
  const blob = schemeRoute(resolved) === ROUTE_BLOB ? navigationBlob(resolved, initiator) : undefined;
  dom.planLocation(resolved, !!replace, initiator ?? undefined, policy, activated, blob || undefined);
  // (…a window's due at the event loop's navigation turn, as a frame's is — behind what is due at this instant, ahead of
  // what falls due later: left to the end of the driver's step, a pop-up's document came after every timer its opener
  // had due in that step, 30 ms on and more — Chrome and Firefox: `t0, t4, popup-script`, rvw `L01`, `R13`)
  if (dom.isSteppedWindow()) hostSteps.queueNavigationTurn();
}
// (…which ends a `javascript:` URL's begun before it in that navigable: navigation_plan.rs `navigationBegun`)
export function planFrameNavigation(realm, url, replace, initiator, policy, activated) {
  const planned = dom.planFrameLocation(realm, url, !!replace, initiator ?? undefined, policy, activated);
  if (planned === PLANNED) {
    const target = realm === undefined ? globalThis : hostNamespace.contextGlobal(realm);
    engineOf(target)?.navigationBegun();
    hostSteps.queueNavigationTurn();
  }
  if (planned === PLANNED_FRAGMENT) {
    const target = realm === undefined ? globalThis : hostNamespace.contextGlobal(realm);
    stepsOf(target).fragmentNavigate(url, replace === true);
  }
}
// The blob of the `blob:` URL `url` a top-level navigation to it begins with: read from the realm of the document that
// began it (`initiator`), else this one, else the page's — each realm's local store holds the blobs it made.
function navigationBlob(url, initiator) {
  const NS = hostNamespace;
  for (let i = 0, list = [initiator != null ? NS.contextGlobal(initiator) : null, globalThis, NS.contextGlobal(0)]; i < list.length; i++) {
    const realm = list[i];
    const blob = realm && stepsOf(realm)?.readBlobForWindow(url);
    if (blob) return blob;
  }
  return undefined;
}
// The page's plan as the host takes it and runs the tasks due before it navigates (navigation_plan.rs): its location
// navigation, its reload and a frame's submission to it — `ownPlanned` which are, and whether the host plans a
// navigation of a frame — and its stash around those tasks.
hostSteps.takeLocation = () => dom.takeLocation();
hostSteps.takeReload = () => dom.takeReload();
hostSteps.takeFrameSubmission = () => dom.takeFrameSubmission();
hostSteps.takeWindowNavigations = (first) => dom.takeWindowNavigations(first);
// …and whether any is planned, or a traversal queued that will plan one (navigation_plan.rs `windowsPlanned`).
hostSteps.windowsPlanned = () => dom.windowsPlanned();
hostSteps.takeFrameNavigations = (kind, first) => dom.takeFrameNavigations(kind, first);
hostSteps.releaseFrameSandbox = (realm) => dom.releaseFrameSandbox(realm);
// …and the first of the frames' submissions it routes (navigation_plan.rs `takeRoutedSubmission`), and where one it
// makes for the user goes (`submissionRoute`) — `[how, at, own, script, referrerSource, referrerPolicy, container]`
// (`route_items`), a frame chosen whose navigable has no document yet made one now, by the realm its container is in, as
// a navigation of it begins (`realmHooks.frameWindow`): the route the host takes without its container.
function builtRoute(route, at) {
  const how = route[at], container = route[at + 6];
  const built = listSlice(route, 0, at + 6);
  if (how !== 'unbuilt') return built;
  try { hooksOf(realmGlobalOf(route[at + 1])).frameWindow(container[0]); } catch (_) {}
  const realm = frameRealmOf(container[0]);
  built[at] = 'frame';
  built[at + 1] = realm;
  if (realm !== null && realm !== undefined) return built;
  // (…nowhere where none could be made — past the nesting limit, deferred by an activating service worker — its navigation
  // finalized with none, its document's load delayed by it no more)
  frameNavigationFinalized(container[0]);
  built[at] = 'none';
  built[at + 1] = null;
  return built;
}
hostSteps.takeRoutedSubmission = () => {
  const s = dom.takeRoutedSubmission();
  return s === null ? null : builtRoute(s, 2);
};
hostSteps.submissionRoute = (realm, target, rel, action) => builtRoute(dom.submissionRoute(realm, target, rel, action), 0);
hostSteps.ownPlanned = () => dom.ownPlanned();
hostSteps.navigationAwaited = () => dom.navigationAwaited();
hostSteps.flushedLocation = () => dom.flushedLocation();
hostSteps.flushBegin = () => dom.flushBegin();
hostSteps.flushEnd = () => dom.flushEnd();
hostSteps.flushRestore = (drop) => {
  const flushed = dom.flushRestore(drop === true), restored = flushed[0];
  for (let i = 0, list = flushed[1]; i < list.length; i++) {
    const realm = list[i];
    stepsOf(realmGlobalOf(realm)).requeueTraversals();
  }
  return restored;
};
// HTML: `href`'s setter, `assign` and `replace` encoding-parse the given value relative to the ENTRY settings object —
// the document of the script that called them, whichever window's location it is — a failure a SyntaxError, so a
// malformed URL never reaches the navigation. `member` the words of the message: Chrome's. The entry realm is the
// engine's (navigables.rs `entryRealm`): an event listener's, a script's the host runs — an opener's `w.location.href
// = 'x'` resolved against the opener — a timer's callback's — else, where none entered one, the realm whose member
// was called: `location.assign.call(frame.location, 'x')` resolves against the page, as HTML has it.
function entryURL(input, member) {
  const doc = entryDocument();
  const parsed = doc ? parseDocumentURL(doc, input) : parseURL(input, currentHref())?.href ?? null;
  if (parsed !== null) return parsed;
  throw new DOMException(`Failed to ${member} on 'Location': '${input}' is not a valid URL.`, 'SyntaxError');
}
// …the entry realm — the entered context's where none is entered by name (a listener of a page of one realm opening and
// navigating a pop-up, a promise job: navigables.rs `enteredGlobal`), -1 for none known — and its document, this
// realm's for one gone.
function entryRealm() {
  const entry = dom.entryRealm();
  return entry >= 0 ? entry : enteredRealm();
}
function entryDocument() {
  const entry = entryRealm();
  if (entry < 0 || entry === realmHooks.realmId()) return globalThis.document;
  try { return hostNamespace.contextGlobal(entry)?.document ?? globalThis.document; } catch (_) { return globalThis.document; }
}
// HTML: a Location's members — but `href`'s setter and `replace()`, which have no security check — throw a SecurityError
// where its relevant Document is not same origin-domain with the entry settings object's (navigables.rs
// `locationAccess`, one engine call): a script that took the Location of a window it was same origin-domain with, until
// a `document.domain` write moved one of the two origins. (No other script reaches another origin's: a WindowProxy
// hands it a cross-origin Location of its own, platform-globals.js `crossOriginLocation` — so where no domain was ever
// written in the session, `domainWrites` none, there is nothing to ask.) A script's alone: the bindings' own steps read
// the document's URL as the engine has it (document-origin.js `realmURL`).
const UNCHECKED_LOCATION_MEMBERS = new InternalSet(['set_href', 'replace']);
function locationSecurityCheck() {
  if (dom.domainWrites[0] === 0 || dom.locationAccess()) return;
  throw new DOMException('Blocked a frame from accessing a cross-origin frame.', 'SecurityError');
}
// …the entered context's realm (-1 for none known).
function enteredRealm() {
  try { return hostNamespace.contextOf(dom.enteredGlobal()) ?? -1; } catch (_) { return -1; }
}
// Location (HTML §7.2.4), generated from its IDL: one per window — this realm's `location` — every member its own,
// unforgeable property. Its URL is the document's (`urlPart`, as `updateLocation` sets it); each setter sets a part
// of a copy of it as the URL Standard's setter does (url_ops.rs `location_set`) and navigates there, a fragment one in the
// document. A member of another realm's binding run on it is its own realm's (`ownRealm`): an iframe's location
// navigates that iframe, whoever's `assign` is called on it.
const REALM = {};
const locationOf = (o) => slotsOf(o, 'Location');
registerInterface('Location', (o) => locationOf(o) !== undefined);
// (…a navigation to `url`, an absolute URL: a javascript: one run in the realm, a fragment one in the document, any
// other through the host)
// (…none of a realm whose document is not fully active — its frame navigated away or removed, a script of its still
// running: its Location's relevant Document is null, which navigates nothing — nor of one being unloaded, or asked
// whether it may be: HTML "navigate" ignores a navigation while its document's unload counter is above 0, the one
// unloading it the one that wins — Chrome)
function navigateTo(url, replace = false, initiator = undefined, policy = '', activated = undefined) {
  if (!dom.documentFullyActive() || dom.unloading(realmHooks.realmId())) return;
  if (realmHooks.navigateJavascriptURL(url, null)) return;
  if (!tryFragmentNavigate(url, replace)) dispatchNav(url, replace, initiator, policy, activated);
}
// HTML's shared declarative refresh steps' navigation — a `<meta http-equiv=refresh>`'s, a `Refresh` header's — of this
// document's navigable to `url`, its session history entry replaced, by this document, with no user involved.
realmHooks.declarativeRefresh = (url) => navigateTo(url, true, undefined, '', false);
// …made of this realm's navigable by the document of realm `initiator` (`open()`'s of a navigable it chose, a `_top` /
// `_parent` link's — `policy` the referrer policy its `rel` / `referrerpolicy` sets, '' for the document's): a
// javascript: URL of its evaluated here only where its origin is this one's (HTML "navigate to a javascript: URL":
// none across origins).
// (…`activated` the source snapshot's activation where the host took it before a new window consumed it — Driver
// `open_realm_window` — else the initiator's as it is now)
hostSteps.navigateFrom = function (url, initiator, policy = '', activated = undefined) {
  if (dom.navigationVerdict(initiator, realmHooks.realmId(), url, false) !== 'navigate') return;
  navigateTo(url, false, initiator, policy, activated);
};
// (…its setters': the URL a part's setter navigates to, if any, and a SyntaxError for a protocol that is none — the
// engine's, in the document's encoding (url_ops.rs `location_set`))
function setPart(part, value, incumbent) {
  const url = dom.locationSet(currentHref(), part, value, documentEncoding(globalThis.document));
  if (url !== null) navigateAs(incumbent, url, false, `set the '${part}' property`);
}
// HTML "Location-object navigate": a navigation its document plans before it is completely loaded — its parse, a `load`
// handler — with no transient activation of the document navigating it replaces its session history entry (Chrome:
// `location.href` as a page loads leaves no entry of it to go back to); `replace()`'s always does.
function locationObjectNavigate(url, replace = false, initiator = undefined) {
  const loading = !dom.docCompletelyLoaded(nidOf(globalThis.document)) && !dom.sourceActivation(initiator ?? -1);
  navigateTo(url, replace || loading, initiator);
}
// …as another realm's script navigates it — a cross-origin Location's `href` set or `replace()` called, whose caller
// is known (platform-globals.js `crossOriginLocation`) — that realm its initiator: the document that navigates it.
realmHooks.locationNavigateFrom = (url, replace, initiator) => locationObjectNavigate(url, replace, initiator);
// …and as the script of the realm whose global is `incumbent` calls one of its members (HTML: "Location-object navigate"'s
// source document the incumbent's): another realm's its initiator — a frame's `top.location.href = …` its Referer the
// frame's document, an about:blank's base URL that document's — where its sandboxing allows it to navigate this window,
// a SecurityError where it does not, and a javascript: URL navigating nowhere across origins (navigables.rs
// `navigationVerdict`). `words` the member's, the message's. (…and none at all by a script whose document is no longer
// fully active — its frame removed, its realm navigated away and dropped: Chrome, whose `Location::SetLocation`
// returns where the incumbent window has no frame, and Firefox for a removed frame; HTML is silent)
function navigateAs(incumbent, url, replace, words) {
  const own = realmHooks.realmId(), initiator = realmOfGlobal(incumbent);
  if (initiator === own) return locationObjectNavigate(url, replace);
  if (initiator === null) return;
  const verdict = dom.navigationVerdict(initiator, own, url, true);
  if (verdict === 'refused') {
    throw new DOMException(`Failed to ${words} on 'Location': The current window does not have permission to navigate the target frame to '${url}'.`, 'SecurityError');
  }
  if (verdict === 'navigate') locationObjectNavigate(url, replace, initiator);
}
const locationSteps = {
  get_href: currentHref,
  set_href: (loc, url, incumbent) => navigateAs(incumbent, url, false, "set the 'href' property"),
  // `origin` is the serialization of THIS document's URL's origin. For a frame whose URL is opaque — about:blank (empty
  // `<iframe>`), srcdoc, or a javascript: URL — that origin is the opaque "null", even though the document's own
  // origin (`window.origin`) is the inherited parent (carried separately). The override is seeded as the document is
  // created (document_init.rs `documentCreate`) and the engine's to answer with; decoupling it from `href`
  // keeps the realm's location string — and thus base-target / named-frame navigation — untouched. (self-origin.sub
  // about:blank / srcdoc subtests.)
  get_origin: () => urlPart('origin'),
  assign: (loc, url, incumbent) => navigateAs(incumbent, url, false, "execute 'assign'"),
  replace: (loc, url, incumbent) => navigateAs(incumbent, url, true, "execute 'replace'"),
  reload() {
    // In a NESTED browsing context (a frame realm) reload re-navigates THAT frame, not the top page: planned for the
    // host (frame_navigation.rs `planFrameReload`), which re-navigates the owning iframe at the event loop's navigation
    // turn (mirrors dispatchNav). The
    // page's realm — and a window's `window.open` made in this isolate, its own top — keeps the top-level reload: a
    // navigation planned as any other, which replaces the one planned before it (Chrome: `location.href = '/b';
    // location.reload()` reloads the document it is at).
    if (realmNested()) {
      dom.planFrameReload();
      hostSteps.queueNavigationTurn();
      return;
    }
    // (…none of a window still at its initial about:blank with the navigation it was opened for planned: that one goes on
    // — Chrome and Firefox measured: `w = open(url); w.location.reload()` loads `url`, once — where one `open()` made at
    // no URL reloads as a new about:blank)
    const doc = globalThis.document;
    if (doc && hasState(doc, STATE_INITIAL_ABOUT_BLANK) && dom.ownPlanned() & OWN_LOCATION) return;
    // (…with this window's transient activation as it begins: the source snapshot of the document it reloads — and a
    // document at a `blob:` URL its blob, which a window's reload makes it of again)
    const here = currentHref();
    const blob = schemeRoute(here) === ROUTE_BLOB ? navigationBlob(here, null) : undefined;
    dom.planReload(dom.sourceActivation(-1), blob || undefined);
  },
  // (…its ancestors' origins, nearest first: its parent's, its parent's parent's, … — the same list every time, as it
  // was when the location was made)
  get_ancestorOrigins(loc) {
    const s = locationOf(loc);
    return s.ancestorOrigins ??= domStringList(ancestorOrigins());
  }
};
for (const part of ['protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']) {
  locationSteps[`get_${part}`] = () => urlPart(part);
  locationSteps[`set_${part}`] = (loc, value, incumbent) => setPart(part, value, incumbent);
}
// (…`history.go(0)`'s reload, which is no script's use of the Location: history.js)
const reloadSteps = locationSteps.reload;
export const reloadDocument = () => reloadSteps();
for (const [member, step] of Object.entries(locationSteps)) {
  if (UNCHECKED_LOCATION_MEMBERS.has(member)) continue;
  locationSteps[member] = (loc, value, incumbent) => {
    locationSecurityCheck();
    return step(loc, value, incumbent);
  };
}
// (…a window's parent the global, not the WindowProxy its `realmHooks.parent` may be; the top window's none)
const rawWindow = (win) => win && rawWindowOf(win);
function ancestorOrigins() {
  const origins = newList();
  for (let win = globalThis, parent = rawWindow(parentOf(win)); parent && parent !== win; win = parent, parent = rawWindow(parentOf(win))) {
    // (…its realm's document's origin, the engine's — "null" for one dropped)
    const realm = realmOfGlobal(parent);
    listPush(origins, (realm != null && dom.realmOrigin(realm)) || 'null');
  }
  return builtList(origins);
}
// (…the URL `href`'s setter, `assign` and `replace` take resolved against the entry's document before the location's
// own realm navigates to it)
const steps = ownRealm(REALM, 'Location', locationOf, locationSteps);
for (const [member, words] of [['set_href', "set the 'href' property"], ['assign', "execute 'assign'"], ['replace', "execute 'replace'"]]) {
  const step = steps[member];
  steps[member] = (loc, url, incumbent) => step(loc, entryURL(url, words), incumbent);
}
const { iface: Location, members: defineLocationMembers } = defineLocation(steps);
// HTML's Location is an exotic object: its prototype is not to be changed nor it made inextensible (§7.2.4.1
// [[SetPrototypeOf]], [[PreventExtensions]]) — the Proxy a page holds, the object its members are defined on behind it.
const target = objectCreate(Location.prototype);
const location = new Proxy(target, { __proto__: null,
  setPrototypeOf: (t, proto) => proto === objectGetPrototypeOf(t),
  preventExtensions: () => false
});
const slots = makeSlots(location, 'Location');
slots.realm = REALM;
slots.ancestorOrigins = null;
// …its members defined as a window realm is made from the snapshot — not in it: those that navigate are the engine's
// native operations (`incumbent`, gen_bindings.mjs), which exist from the realm on — once, a Window kept as its
// Document is renewed keeping its Location (window.js `installWindowInterface`). HTML "set up a Location object": its
// own `valueOf` (Object.prototype's) and @@toPrimitive (undefined) after them, neither of them to be changed.
let membersDefined = false;
const objectValueOf = Object.prototype.valueOf, toPrimitive = Symbol.toPrimitive;
export function defineLocationObject() {
  if (membersDefined) return;
  membersDefined = true;
  defineLocationMembers(target);
  objectDefineProperty(target, 'valueOf', { __proto__: null, value: objectValueOf, writable: false, enumerable: false, configurable: false });
  objectDefineProperty(target, toPrimitive, { __proto__: null, value: undefined, writable: false, enumerable: false, configurable: false });
}
const setLocationFromUrl = (url) => dom.setLocationURL(url || '');

// The window's Location (window.js: `window.location`, [PutForwards=href] — `window.location = X` is
// `location.href = X`).
export { location };
// …and this realm's URL, as whichever realm asks for it — a window's, a worker's script's — read off the slot, not the
// `location` a page or a worker script can shadow (base-url.js `documentURL`).
NATIVE_REALM.realmURL = currentHref;

// HTML "navigate to a fragment", every same-document fragment navigation's — an anchor / area click (dom-nodes.js
// `anchorActivateNavigate`), a `location.hash` / `href` / `assign` / `replace` (the setters below) — the engine's: its
// history entry and its URL (session_history.rs `navigateToFragment`), none where `destHref` is no fragment of the document's
// (false: the caller loads it — assigning a fragmentless URL its own reloads). Then the document updated for the entry
// as a traversal's is (history.js `updateDocumentForHistoryStep`: its state, `popstate` at once, `hashchange` queued
// where the fragment changed) and scrolled to the fragment.
export function tryFragmentNavigate(destHref, replace = false) {
  const moved = dom.navigateToFragment(destHref, replace);
  if (moved === undefined) return false;
  engineWritten();
  updateDocumentForHistoryStep(moved[0], moved[1], null, moved[0] !== moved[1]);
  retarget(urlPart('hash'));
  return true;
}
// …and a fragment navigation of this document another's navigation of it makes (a link whose target names this frame:
// location.js `planFrameNavigation`).
hostSteps.fragmentNavigate = (url, replace) => tryFragmentNavigate(url, replace);

// The document's URL set to `url` — always an absolute one: a load's, a history step's, a pushState / replaceState
// URL the History API parsed against its document's base URL (history.js `pushOrReplaceState`; `historyApi`: one
// that scrolls to no fragment and keeps the target).
hostSteps.updateLocation = function (url, historyApi = false) {
  const s = String(url || '');
  // (…a URL change observable progress, which the settle generation moves on as on a DOM mutation: the engine's,
  // realm_location.rs `setLocationURL`; a load's or a traversal's fragment the new target's)
  setLocationFromUrl(s);
  engineWritten();
  if (!historyApi) retarget(urlPart('hash'));
};

// A load, a fragment navigation or a traversal gives the document a new target fragment (target.js), whose change moves
// the style-state generation (dom.rs `set_target`). A history API URL change is none of those — pushState /
// replaceState leave the target where it was.
function retarget(newHash) {
  if (globalThis.document) setTargetHash(newHash);
}
