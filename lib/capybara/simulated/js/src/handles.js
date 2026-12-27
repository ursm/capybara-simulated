// A node's HANDLE, what Ruby names it by: its arena slot — the isolate's, so it names it apart from every other realm's
// nodes too — plus one, 0 being Ruby's "none". The engine hands the node back by it (`nodeOf`) for as long as the slot
// is the node's: a handle to a node V8 collected names nothing, never the node its slot went to next (its generation),
// and whether the node is still in the document is Ruby's to ask (`alive`). An Attr, which has no slot, has none.
// A realm answers for its own nodes only — the ones of the trees it holds (`realmOf`, which adoption moves): Ruby asks
// each realm for the nodes it found there, and a frame's form is no node of its parent's.
import { nidOf } from './node-identity.js';
import { dom, hooksOf, hostObject, hostSteps, realmGlobalOf, realmHooks, stepsOf } from './engine.js';

export function handleOf(n) {
  return n != null && nidOf(n) >= 0 ? nidOf(n) + 1 : 0;
}
export function lookup(h) {
  if (typeof h !== 'number' || !(h > 0)) return null;
  return dom.realmOf(h - 1) === dom.realmId ? dom.nodeOf(h - 1) : null;
}

// The realm a request this global makes is made as: its own — or, a worker's, the worker's, by its handle negated (the host
// names a worker so, asking no document's realm from the worker's thread).
export const requestingRealm = () => (realmHooks.isWorker ? -dom.workerHandle() : realmHooks.realmId());

// The document the realm has loading, by the token the host's asset memo names it with (`assetDocumentStarted`):
// what a fetch through the asset cache is made for.
let documentToken = null;
export const docToken = () => documentToken;
export function setDocToken(token) { documentToken = token; }
// …and the connect walks under way (a parser batch's, an insertion's), which a frame not yet ready in one reads none of.
let connectWalks = 0;
export function connectWalkBegin() { connectWalks++; }
export function connectWalkEnd() { connectWalks--; }
export const inConnectWalk = () => connectWalks > 0;

// A subtree taken out of its parent outside the DOM's mutation algorithms — a declarative shadow root's template, a
// document's children as it is opened or parsed again — whose steps are the engine's within them (mutation.rs
// `removing_steps`): the browsing contexts in it discarded — their unload runs script, which may take more out — then the
// removing steps, the engine's (dialogs.rs `removingSteps`) but for what the bindings do of them. The engine names the
// frames (`leavingElements`).
export function subtreeRemoved(node) {
  if (!node || !(nidOf(node) >= 0)) return;
  const frames = dom.leavingElements(nidOf(node), 1);
  if (frames !== undefined) for (let i = 0; i < frames.length; i++) {
    const el = frames[i];
    discardBrowsingContext(el);
  }
  dom.removingSteps(nidOf(node));
}
// The realm the active document of a frame container's navigable is in (navigables.rs), or null — none yet, or no
// container.
export function frameRealmOf(el) {
  const realm = dom.frameRealm(nidOf(el));
  return realm < 0 ? null : realm;
}
// The focus chain moved (focus_update.rs `commit`, a window made): the host told, which hands it to the service worker
// registry (`WindowClient.focused`).
export function focusChanged() {
  const note = hostObject.focusChanged;
  if (typeof note === 'function') { try { note(); } catch (_) {} }
}
hostSteps.focusChanged = focusChanged;
// HTML "destroy a child navigable" of a container removed from its document (the engine's: frame_navigation.rs
// `containerDiscarding` / `containerDiscarded`): its documents destroyed first, deepest first over the nested tree —
// their unloading cleanup steps run and their realms go, so the event loop runs no task of a dead frame's — with no
// pagehide, no unload, no beforeunload, which only "unload a document" fires, on a navigation away. The spec over
// Chrome 159 and Firefox 162, which fire them on `iframe.remove()` (measured 2026-12-24; the user ruled for the text, which
// browsers mean to follow: whatwg/html#10194): insertion-removing-steps-iframe pins the spec, and the keepalive WPTs
// whose beacon an unload handler sends after `iframe.remove()` assume Chrome's (allowlisted). One a handler of a document
// above it removes as that one unloads — a navigation away — is one of its descendants, which "unload a document and its
// descendants" unloads with it: its pagehide and unload fire (Chrome and Firefox alike). Then its navigable destroyed with its
// navigation's state, the WindowProxies it lost told, and its document's load asked about again. A re-inserted frame gets a
// new one.
export function discardBrowsingContext(node) {
  if (dom.navigationsMade[0] !== 0 && frameRealmOf(node) != null) stepsOf(realmGlobalOf(frameRealmOf(node))).navigableDestroyed();
  const destroy = dom.containerDiscarding(nidOf(node));
  if (destroy !== null) realmHooks.destroyFrame(destroy[0], destroy[1]);
  const discarded = dom.containerDiscarded(nidOf(node));
  if (discarded[0] && hostObject.lostWindowProxies) hostObject.lostWindowProxies();
  realmHooks.loadBlockerSettled?.();
  if (discarded[1] >= 0) hooksOf(realmGlobalOf(discarded[1]))?.loadBlockerSettled?.();
}
