import { isHtml } from './constants.js';
import { nidOf } from './node-identity.js';
import { dom, hooksOf, hostSteps, realmGlobalOf, realmHooks } from './engine.js';

// A frame container's navigation as it goes — the engine's (frame_navigation.rs), keyed by the container: where its
// navigation is, which of them is its latest, and the URLs one carries. What each flag means:
// The element's `load` for the navigation under way is fired or queued (`maybeFireFrameLoad`): a reconnect fires no other.
export { LOAD_FIRED as FN_LOAD_FIRED } from './generated/engine/frame_navigation.js';

// (1 << 1 free)
// The frame's old document stays its own until the new one's response is in, the build that takes it unloading it
// (`renavigateFrame`, `realmHooks.commitFrameNavigation`), on the navigation's task (timers.rs `BEHIND`).
export { COMMIT_PENDING as FN_COMMIT_PENDING } from './generated/engine/frame_navigation.js';

// The build is parked on a service worker still activating, no `load` owed until it runs again.
export { DEFERRED_SW as FN_DEFERRED_SW } from './generated/engine/frame_navigation.js';

// (1 << 4: the build is under way — the engine's own, unload_walks.rs `frameBuildBegin`)
// (1 << 5: the navigation is a reload, `isReloadNavigation` — the engine's own, frame_navigation.rs `RELOAD_NAV`)
// The container's post-insertion step ran: its browsing context exists, so `contentWindow` answers one even inside the
// connect walk that inserted it.
export { CONTEXT_READY as FN_CONTEXT_READY } from './generated/engine/frame_navigation.js';

// (1 << 7: its `src` was refused as its attributes were last processed — a document above it — a build of it loading its
// initial document until a navigation of it begins: the engine's own, frame_navigation.rs `processFrameSrc`)
// The element's `load` for the navigation under way is queued and not fired yet, its document's own load delaying it or
// not: it delays the container's document's load until it fires (frame_navigation.rs `load_delayed_here`).
export { LOAD_OWED as FN_LOAD_OWED } from './generated/engine/frame_navigation.js';

// The element's `load` is being dispatched (HTML "iframe load event steps": its "iframe load in progress" flag) — a
// `document.open()` of its document from a listener mutes the load the written document would fire at it.
export { LOAD_IN_PROGRESS as FN_LOAD_IN_PROGRESS } from './generated/engine/frame_navigation.js';

// The navigation's document is built on a task that has not run yet (`maybeFireFrameLoad`): HTML navigates a frame in
// parallel with its container's document, so a read of its window meanwhile is answered with its initial about:blank
// document's, made then — the build commits over it (`realmHooks.frameWindow`).
export { BUILD_QUEUED as FN_BUILD_QUEUED } from './generated/engine/frame_navigation.js';

// (1 << 11 free)
// Its document is still to be asked whether it may be unloaded — a script's navigation of it has asked as it began — in
// parallel with the task that began it (HTML "navigate"), here the navigation's own task, before anything is fetched
// (`realmHooks.framePrompted`).
export { PROMPT_OWED as FN_PROMPT_OWED } from './generated/engine/frame_navigation.js';

// It is an `<object>`'s or an `<embed>`'s processing of its resource, whose response says whether there is a document.
export { RESOURCE_NAV as FN_RESOURCE_NAV } from './generated/engine/frame_navigation.js';

// The session history entry it pushes as it commits replaces the current one instead (`FN_URL_HISTORY`).
export { HISTORY_REPLACE as FN_HISTORY_REPLACE } from './generated/engine/frame_navigation.js';

// Its attributes' navigation is put off until the frame nears the viewport (`loading=lazy`): its window its initial
// about:blank document's.
export { PUT_OFF as FN_PUT_OFF } from './generated/engine/frame_navigation.js';

// …a navigation of its navigable to a URL a document made, not its attributes' processing (frame_navigation.rs `URL_NAV`).
export { URL_NAV as FN_URL_NAV } from './generated/engine/frame_navigation.js';
import { URL_SRC as FN_URL_SRC, URL_HISTORY as FN_URL_HISTORY, URL_RELOAD as FN_URL_RELOAD } from './generated/engine/frame_navigation.js';
export { FN_URL_SRC, FN_URL_HISTORY, FN_URL_RELOAD };

// A container of a child navigable: an `<iframe>` or a `<frame>`, always; an `<object>` or an `<embed>` (a plugin element)
// where its resource makes it one (plugins.rs), its navigable made by that alone, never by a read of its window.
export const isFrameElement  = (el) => isHtml(el, 'iframe') || isHtml(el, 'frame');
export const isPluginElement = (el) => isHtml(el, 'object') || isHtml(el, 'embed');

export const frameNavHas = (el, flags) => (dom.frameNav(nidOf(el)) & flags) !== 0;
export const setFrameNav = (el, flags, on) => dom.setFrameNav(nidOf(el), flags, on);

// A navigation of the container's begun — its child navigable's ongoing one (session_history.rs `begin_navigation_of`) —
// and the one under way superseded: the `load` it owed with it, and the container's document's own load, which that
// delayed, asked about again (bridge.entry.js `realmHooks.loadBlockerSettled`, which looks on a task: the superseding
// navigation owes its own by then).
export function supersedeFrameNavigation(el) {
  dom.supersedeFrameNav(nidOf(el));
  realmHooks.loadBlockerSettled?.();
}

// The URLs a navigation carries: the one it started with (the `src` attribute then, null where it had none), the
// session history entry it pushes as it commits, the document URL a reload keeps — undefined where it carries none.
export const takeFrameNavUrl = (el, slot) => dom.frameNavUrl(nidOf(el), slot, true);
export const setFrameNavUrl  = (el, slot, url) => dom.setFrameNavUrl(nidOf(el), slot, url);

// The documents a navigation carries as bytes — `{url, bytes, contentType}`, null for none: a `javascript:` URL's the
// build loads (`FC_NAV`, taken as it does), the one it loaded last, which a reload of a revoked blob: URL
// loads again (`FC_LOADED`), and a blob: URL's a `location` navigation took a reference to before the page could revoke
// it (`FC_PENDING_BLOB`).
export {
  CONTENT_NAV as FC_NAV, CONTENT_LOADED as FC_LOADED, CONTENT_PENDING_BLOB as FC_PENDING_BLOB
} from './generated/engine/frame_navigation.js';
const contentOf = (answer) => answer === null ? null : { url: answer[0], bytes: answer[1], contentType: answer[2] };
// What the document a navigation of `el`'s navigable to blob: URL `url` loads is — the engine's (frame_navigation.rs
// `frameBlobLoaded`), which keeps it as the one loaded last: the snapshot the navigation took (`BLOB_SNAPPED`, moved out of
// `FC_PENDING_BLOB` where `take`), the one a reload of the same document loaded (`BLOB_KEPT`), or none, the blob the URL
// names now to resolve (`BLOB_RESOLVE`).
export { BLOB_RESOLVE, BLOB_SNAPPED } from './generated/engine/frame_navigation.js';
export const frameBlobLoaded = (el, url, reload, take) => dom.frameBlobLoaded(nidOf(el), url, reload, take);
export const frameContent     = (el, slot) => contentOf(dom.frameContent(nidOf(el), slot, false));
export const setFrameContent  = (el, slot, content) => content === null
  ? dom.setFrameContent(nidOf(el), slot)
  : dom.setFrameContent(nidOf(el), slot, content.url, content.bytes, content.contentType);

// HTML "finalize a cross-document navigation" of container `el`'s navigable — its planned navigation taken (the document
// it made delaying the load by its own from there, or none: a 204, a download, a failure), landed, or cancelled: where
// its navigable delays its document's load no more (the engine's: frame_navigation.rs `frameNavigationFinalized`), that
// document's load asked about again, in its own realm.
export function frameNavigationFinalized(el) {
  if (!el) return;
  const realm = dom.frameNavigationFinalized(nidOf(el));
  if (realm < 0) return;
  hooksOf(realmGlobalOf(realm))?.loadBlockerSettled?.();
}
realmHooks.frameNavigationFinalized = frameNavigationFinalized;
hostSteps.frameNavigationFinalized = frameNavigationFinalized;
