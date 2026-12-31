// `globalThis.location` proxy. Its URL components are the realm's
// document URL's, the engine's (realm_location.rs, read by `urlPart`),
// set anew as each document loads and by `updateLocation(url)`.
// Library code (jQuery 1.x feature
// detect, Turbo Drive) reads `.href` early so we need a non-throwing
// initial value at module-init time.
//
// `location.{href,pathname,hash,search} = X` plans a navigation of the
// page's document (location_navigation.rs `navigate`), which the host
// takes; `reload()` plans its reload.

import { documentURL } from './base-url.js';
import { engineWritten } from './mutation-observer.js';
import { scrollToFragment, setTargetHash } from './target.js';
import { FC_PENDING_BLOB, frameNavigationFinalized, setFrameContent } from './frame-nav.js';
import { frameRealmOf } from './handles.js';
import { domStringList } from './dom-string-list.js';
import { defineLocation } from './generated/bindings.js';
import { updateDocumentForHistoryStep } from './history.js';
import { makeSlots, registerInterface, slotsOf, objectCreate } from './webidl.js';
import { crossOriginSecurityError } from './dom-exception.js';
import { ownRealm } from './own-realm.js';
import { REALM as NATIVE_REALM } from './native-query-shadow.js';
import {
  dom, engineOf, hooksOf, hostObject, hostSteps, listSlice, pageList,
  realmGlobalOf, realmHooks, realmOfGlobal, stepsOf
} from './engine.js';
import { objectDefineProperty, objectGetPrototypeOf } from './intrinsics.js';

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
// …and what the Location reads: its browsing context's active document's URL — the next document's where a navigation
// replaced this realm's, about:blank where its browsing context is gone (realm_location.rs `locationPart`).
const locationPart = (part) => dom.locationPart(URL_PARTS[part], true);
// The page's plan as the host takes it and runs the tasks due before it navigates (navigation_plan.rs): its location
// navigation, its reload and a frame's submission to it — `ownPlanned` which are, and whether the host plans a
// navigation of a frame — and its stash around those tasks.
hostSteps.takeLocation = () => dom.takeLocation();
hostSteps.takeReload = () => dom.takeReload();
hostSteps.takeFrameSubmission = () => dom.takeFrameSubmission();
// The document of the frame `container` in realm `parent`, one with none yet, made as a navigation of it begins
// (`realmHooks.frameWindow`): its realm, none where none could be made.
function builtRealm(parent, container) {
  try { hooksOf(realmGlobalOf(parent)).frameWindow(container); } catch (_) {}
  return frameRealmOf(container);
}
hostSteps.takeWindowNavigations = (first) => dom.takeWindowNavigations(first);
// …and whether any is planned, or a traversal queued that will plan one (navigation_plan.rs `windowsPlanned`).
hostSteps.windowsPlanned = () => dom.windowsPlanned();
// …the navigations it planned of frames (frame_navigation.rs `takeFrameNavigations`): one a submission superseded, of a
// frame with no document yet, of the one the submission is to navigate (`builtRoute`), made now.
hostSteps.takeFrameNavigations = (kind, first) => {
  const navigations = dom.takeFrameNavigations(kind, first);
  for (let i = 0; i < navigations.length; i++) {
    const navigation = navigations[i], unbuilt = navigation[10];
    if (unbuilt) navigation[0] = builtRealm(navigation[0], unbuilt[0]) ?? -1;
  }
  return navigations;
};
hostSteps.releaseFrameTarget = (realm) => dom.releaseFrameTarget(realm);
// …and the first of the frames' submissions it routes (navigation_plan.rs `takeRoutedSubmission`), and where one it
// makes for the user goes (`submissionRoute`) — `[how, at, own, script, referrerSource, referrerPolicy, container]`
// (`route_items`), a frame chosen whose navigable has no document yet made one now (`builtRealm`): the route the host
// takes without its container.
function builtRoute(route, at) {
  const how = route[at], container = route[at + 6];
  const built = listSlice(route, 0, at + 6);
  if (how !== 'unbuilt') return built;
  const realm = builtRealm(route[at + 1], container[0]);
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
hostSteps.takeRoutedSubmission = (framed) => {
  const s = dom.takeRoutedSubmission(framed);
  return s === null ? null : builtRoute(s, 2);
};
hostSteps.submissionRoute = (realm, target, rel, action) => builtRoute(dom.submissionRoute(realm, target, rel, action), 0);
hostSteps.ownPlanned = () => dom.ownPlanned();
hostSteps.frameNavigationLeft = () => dom.frameNavigationLeft();
hostSteps.navigationAwaited = () => dom.navigationAwaited();
hostSteps.flushedLocation = () => dom.flushedLocation();
hostSteps.flushedReload = () => dom.flushedReload();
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
// Location (HTML §7.2.4), generated from its IDL: one per window — this realm's `location` — every member its own,
// unforgeable property. Its URL is the document's (`urlPart`, as `updateLocation` sets it); each setter sets a part
// of a copy of it as the URL Standard's setter does (url_ops.rs `location_set`) and navigates there, a fragment one in the
// document. A member of another realm's binding run on it is its own realm's (`ownRealm`): an iframe's location
// navigates that iframe, whoever's `assign` is called on it.
//
// HTML: its members — but `href`'s setter and `replace()`, its CrossOriginProperties — throw a SecurityError where its
// relevant Document is not same origin-domain with the entry settings object's (navigables.rs `checkLocationAccess`):
// another window's, a cross-origin one (platform-globals.js `crossOriginLocation`) a Location of that window's too, or
// one a script took of a window it was same origin-domain with until a `document.domain` write moved one of the two
// origins. (This realm's own has nothing to ask where no domain was ever written in the session, `domainWrites` none —
// but where a realm was retired, whose Location a script may hold as its browsing context goes on to a document of
// another origin: `retiredRealms`.) A script's alone: the bindings' own steps read the document's URL as the engine has
// it (document-origin.js `realmURL`).
const REALM = { window: null };
const locationOf = (o) => slotsOf(o, 'Location');
registerInterface('Location', (o) => locationOf(o) !== undefined, (o) => {
  const slots = locationOf(o);
  if (slots === undefined) return false;
  checkAccess(slots);
  return true;
});
function checkAccess(slots) {
  if (slots.realm !== REALM || dom.domainWrites[0] !== 0 || dom.retiredRealms[0] !== 0) {
    // (…and of a window gone whose realm is another document's now, nobody's)
    if (slots.realm.window === null) throw crossOriginSecurityError();
    dom.checkLocationAccess(realmOfGlobal(slots.realm.window));
  }
}
// The navigations of this realm's document (location_navigation.rs): by the script whose incumbent global is `incumbent`
// calling a Location's member — `navigation` the engine's answer of where it may go — by the document of realm `initiator`
// (`open()`'s, a hyperlink's), and by HTML's shared declarative refresh steps, a `<meta http-equiv=refresh>`'s, a
// `Refresh` header's.
function locationNavigate(win, input, words, replace, incumbent) {
  begin(win, dom.locationNavigation(realmOfGlobal(win), input, words, realmOfGlobal(incumbent)), replace);
}
function begin(win, navigation, replace) {
  if (navigation !== undefined) engineOf(win).navigateLocation(navigation[0], replace, navigation[1]);
}
hostSteps.navigateFrom = (url, initiator, policy, activated) => dom.navigateFrom(url, initiator, policy, activated);
// (…a page's to its own URL the network's, however fresh the HTTP cache has it, as its reload is: Chrome 159 and
// Firefox 162)
realmHooks.declarativeRefresh = (url) => {
  if (url === documentURL(globalThis.document)) hostObject.forgetCachedDocument?.(url);
  dom.navigateFrom(url, null, '', false, true);
};
// …and what the engine goes on with here, in the realm navigated: a frame's `blob:` URL that names no blob of this window's
// the host's to find, which another window of the session may have made…
hostSteps.carryPartitionedBlob = (container, url, navigator) => {
  if (typeof hostObject.partitionBlob !== 'function') return;
  const other = hostObject.partitionBlob(url, engineOf(realmGlobalOf(navigator) ?? globalThis).blobPartitionSite());
  if (other && other.bytes != null) setFrameContent(container, FC_PENDING_BLOB, { url, bytes: other.bytes, contentType: String(other.type || '') || 'text/html' });
};
const locationSteps = {
  get_href: () => locationPart('href'),
  set_href: (loc, url, incumbent) => locationNavigate(globalThis, url, "set the 'href' property", false, incumbent),
  // `origin` is the serialization of THIS document's URL's origin. For a frame whose URL is opaque — about:blank (empty
  // `<iframe>`), srcdoc, or a javascript: URL — that origin is the opaque "null", even though the document's own
  // origin (`window.origin`) is the inherited parent (carried separately). The override is seeded as the document is
  // created (document_init.rs `documentCreate`) and the engine's to answer with; decoupling it from `href`
  // keeps the realm's location string — and thus base-target / named-frame navigation — untouched. (self-origin.sub
  // about:blank / srcdoc subtests.)
  get_origin: () => locationPart('origin'),
  assign: (loc, url, incumbent) => locationNavigate(globalThis, url, "execute 'assign'", false, incumbent),
  replace: (loc, url, incumbent) => locationNavigate(globalThis, url, "execute 'replace'", true, incumbent),
  reload: () => dom.reloadDocument(),
  // (…its document's ancestor origins list, one object for as long as it is the document's (`renewLocation`) — or, where
  // the Location has no document any more, an empty one of the Location's own: below)
  get_ancestorOrigins(loc) {
    const s = locationOf(loc);
    const origins = dom.ancestorOrigins();
    return s.ancestorOrigins ??= domStringList(origins);
  }
};
for (const part of ['protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']) {
  locationSteps[`get_${part}`] = () => locationPart(part);
  locationSteps[`set_${part}`] = (loc, value, incumbent) => begin(globalThis, dom.locationPartNavigation(part, value, realmOfGlobal(incumbent)), false);
}
const steps = ownRealm(REALM, 'Location', locationOf, locationSteps);
// (…`ancestorOrigins` asked of a Location with no document first, which has nothing to keep from anyone, its browsing
// context gone on to another origin's document or not)
const ancestorOriginsOf = steps.get_ancestorOrigins;
steps.get_ancestorOrigins = (loc) => {
  const s = locationOf(loc);
  if (s.realm.window === null || dom.locationInactive(realmOfGlobal(s.realm.window))) return s.emptyOrigins ??= domStringList(pageList());
  checkAccess(s);
  return ancestorOriginsOf(loc);
};
const { iface: Location, members: defineLocationMembers } = defineLocation(steps);
// HTML's Location is an exotic object: its prototype is not to be changed nor it made inextensible (§7.2.4.1
// [[SetPrototypeOf]], [[PreventExtensions]]) — the Proxy a page holds, the object its members are defined on behind it.
// (…its other internal methods the engine's own until a `document.domain` write: platform-globals.js `guardLocation`)
const target = objectCreate(Location.prototype);
export const internalMethods = { __proto__: null,
  setPrototypeOf: (t, proto) => proto === objectGetPrototypeOf(t),
  preventExtensions: () => false
};
const location = new Proxy(target, internalMethods);
const slots = makeSlots(location, 'Location');
slots.realm = REALM;
slots.ancestorOrigins = slots.emptyOrigins = null;
// …of a window kept for its next document (dom-nodes.js `renewDocument`).
realmHooks.renewLocation = () => { slots.ancestorOrigins = null; };
// …its members defined as a window realm is made from the snapshot — not in it: those that navigate are the engine's
// native operations (`incumbent`, gen_bindings.mjs), which exist from the realm on — once, a Window kept as its
// Document is renewed keeping its Location (window.js `installWindowInterface`). HTML "set up a Location object": its
// own `valueOf` (Object.prototype's) and @@toPrimitive (undefined) after them, neither of them to be changed.
let membersDefined = false;
const objectValueOf = Object.prototype.valueOf, toPrimitive = Symbol.toPrimitive;
export function defineLocationObject() {
  if (membersDefined) return;
  membersDefined = true;
  REALM.window = globalThis;
  defineLocationMembers(target);
  objectDefineProperty(target, 'valueOf', { __proto__: null, value: objectValueOf, writable: false, enumerable: false, configurable: false });
  objectDefineProperty(target, toPrimitive, { __proto__: null, value: undefined, writable: false, enumerable: false, configurable: false });
  if (dom.domainWrites[0] !== 0) realmHooks.guardLocation();
}
const setLocationFromUrl = (url) => dom.setLocationURL(url || '');

// The window's Location (window.js: `window.location`, [PutForwards=href] — `window.location = X` is
// `location.href = X`).
export { location };
// …and this realm's URL, as whichever realm asks for it — a window's, a worker's script's — read off the slot, not the
// `location` a page or a worker script can shadow (base-url.js `documentURL`).
NATIVE_REALM.realmURL = currentHref;

// …and the document navigated to a fragment of its own, updated for the entry that made as a traversal's is (history.js
// `updateDocumentForHistoryStep`: its state, `popstate` at once, `hashchange` queued where the fragment changed) and
// scrolled to it.
hostSteps.navigatedToFragment = (oldURL, newURL, type) => {
  engineWritten();
  updateDocumentForHistoryStep(oldURL, newURL, null, oldURL !== newURL, type);
  scrollToFragment(urlPart('hash'));
};
// (…`byUser` a visit's, `initiator` the realm whose document navigates it, where that is another)
hostSteps.fragmentNavigate = (url, replace, byUser = false, initiator = undefined) => {
  if (byUser) dom.navigationBy(null, true);
  try { return dom.navigateToFragment(url, replace, initiator); } finally { if (byUser) dom.navigationBy(); }
};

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

// A load or a traversal gives the document a new target fragment (target.js), as a fragment navigation does, whose change
// moves the style-state generation (dom.rs `set_target`). A history API URL change is none of those — pushState /
// replaceState leave the target where it was.
function retarget(newHash) {
  if (globalThis.document) setTargetHash(newHash);
}
