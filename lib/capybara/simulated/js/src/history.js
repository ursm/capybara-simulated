// History API — pushState / replaceState record the URL + state in the session history of the document's top-level
// traversable (session_history.rs): the page's joint one, its frames' with it, or that of a window `window.open` made in
// this isolate — so back/forward traversal can fire the spec's same-document `popstate` (within a chain of pushState
// entries) or fall through to a real navigation (when crossing a visit boundary). `history.back()` / `forward()` /
// `go(delta)` append to that traversable's traversal queue (`historyTraverse`) — a frame's as the page's: they traverse
// the one history — whose task the engine applies (`applyTraversal`): a move within the top-level document updated here,
// a document made again — or a frame's — planned for the host.

import { HashChangeEvent, PopStateEvent } from './events.js';
import { fireEvent } from './dispatch.js';
import { defineHistory } from './generated/bindings.js';
import { eachTraversalDue, fireNavigate, navigationEntriesUpdated, navigationTold, scrollSuppressed } from './navigation.js';
import { apiBaseURL } from './platform-globals.js';
import { deserializeFromStorage, serializeForStorage } from './structured-clone.js';
import { parseURL } from './url-parse.js';
import { PLATFORM, slotsOf } from './webidl.js';
import { queueTask } from './timers.js';
import { DOMException } from './dom-exception.js';
import { documentOrigin, realmURL } from './document-origin.js';
import { dom, hooksOf, hostNamespace, hostSteps, realmGlobalOf, realmHooks, stepsOf } from './engine.js';

// History (HTML §7.4.2), generated from its IDL — made by the platform alone, the window's `history`. Its slots: the
// classic history API state of its document's current entry (a copy of what pushState / replaceState was given, or
// what a traversal restored) and the scroll restoration mode of a document of no entry yet (its initial about:blank's):
// any other's is its entry's (session_history.rs `historyScrollRestoration`).
const historyOf = (o) => slotsOf(o, 'History');

// The realm whose `history` it is — of the page (0), of a frame of it, or of another traversable's document.
const realmId = () => (typeof realmHooks.realmId === 'function' ? realmHooks.realmId() : 0);

// HTML "shared history push/replace state steps": the state serialized — a DataCloneError for what cannot be
// (StructuredSerializeForStorage), the bytes the entry keeps, `history.state` a copy read back of them — and the URL,
// given one (not null, nor the empty string, which keep the document's own, its fragment too), parsed against the
// document's base URL and one it can have its own rewritten to (url_ops.rs `can_rewrite`: of its origin, and on a
// non-HTTP(S) one differing in its fragment alone) — a SecurityError otherwise; then the entry pushed, or the current
// one replaced, with them.
function pushOrReplaceState(history, name, data, url) {
  const own = membersOf(history);
  fullyActive(history, running(name));
  const serialized = serializeForStorage(data, `${running(name)}: `);
  const target = own.rewritten(url);
  if (target.refused !== null) throw new DOMException(`${running(name)}: ${target.refused}`, 'SecurityError');
  own.navigate(history, serialized, target.url, name === 'pushState');
}

// …and its traversals: `go(0)` a reload of the browsing context (HTML) — through location.reload(), which reloads THIS
// context (the owning frame in a nested realm, so a controlling SW sees isReloadNavigation) — any other delta a
// traversal of its session history, a task of its own (HTML "traverse the history by a delta" appends it to the
// traversable's session history traversal queue, which runs in parallel and queues the step's application back): a
// same-document one's `popstate` after the script that asked, its microtasks and every task due as it ends — a timer
// it set after too (Chrome and Firefox, measured 2026-10-24 in real time: after, micro, t0, pop; Chrome under virtual
// time runs it before the timer).
// (…`now`: none queued, the caller applying the queue at once — the driver's, with no script on the stack)
function traverse(delta, now = false) {
  if (delta === 0) {
    dom.reloadDocument();
    return;
  }
  // (…the engine's queue, which the driver applies ahead of a navigation planned with it, should it take what the page
  // planned before the task runs)
  // (…its task's delay the engine's to say: none where it makes a document again, a turn where it moves within them —
  // on the event loop of the traversable's top-level document, a frame's asking or not, which may be gone by then)
  // (…`now` the driver's, the user's: its documents made by no document's request — session_history.rs `Queued::by_user`)
  const parts = dom.historyTraverse(delta, now);
  if (!now) queueTraversal(parts);
}
function queueTraversal(parts) {
  const token = parts[0], delay = parts[1], top = parts[2];
  if (!token) return;
  hooksOf(top === realmId() ? globalThis : realmGlobalOf(top)).queueTraversalTask(token, delay);
}
// …and those the Navigation API asks for: to the entry at `index` of its list, or — a listener having made a traversal its own —
// on to step `step` of it.
// (…whether its sandboxing lets it)
realmHooks.traverseToEntry = (index) => {
  const parts = dom.historyTraverseTo(index);
  if (parts !== null) queueTraversal(parts);
  return parts !== null;
};
realmHooks.resumeTraversal = (step) => queueTraversal(dom.historyTraverseTo(0, step));
realmHooks.queueTraversalTask = (token, delay) => queueTask(() => applyTraversal(token), delay);
// …its task: the traversal applied by the engine, each step that moves the top-level document within it updating it
// here — one that makes it again, or moves a frame, the host's, as the task ends (navigation_plan.rs `Traversal`,
// `FrameTraversal`).
// (…the top-level document's, whichever realm of its tree asked: a frame's `history` traverses its window's)
// (…`byHost`: applied by the host, which takes what it planned itself — no navigation turn to hand it over)
// (…each told to its document's `navigation` first, where one of the agent has any: navigation.js)
function applyTraversal(token, all = false, byHost = false) {
  if (dom.navigationsMade[0] === 0) applyDue(token, all, byHost);
  else eachTraversalDue(token, all, (due) => applyDue(due, false, byHost));
}
function applyDue(token, all, byHost) {
  const moves = dom.applyTraversal(token, all, byHost);
  if (moves === null) return;
  const window = moves[0] === realmId() ? globalThis : hostNamespace.contextGlobal(moves[0]);
  if (moves[1] && !byHost) hostSteps.queueNavigationTurn();
  // (…each frame whose navigation it let go of finalized, its container's document's load delayed by it no more: as
  // frame-nav.js `frameNavigationFinalized`)
  for (let i = 0, list = moves[2]; i < list.length; i++) {
    const realm = list[i];
    hooksOf(realmGlobalOf(realm))?.loadBlockerSettled?.();
  }
  const steps = stepsOf(window);
  for (let i = 3; i < moves.length; i += 5) steps.updateForHistoryStep(moves[i], moves[i + 1], moves[i + 2], moves[i + 3], moves[i + 4]);
}
// …and the traversals of the windows of this isolate that make a document again, applied as the task that asked ends —
// each through its window's realm, every one it queued — as the host applies the page's (browser.rb
// `apply_planned_traversals_before_navigations`): the document each makes the host's then, its tasks finding none.
hostSteps.applyWindowTraversals = () => {
  for (let i = 0, list = dom.windowsTraversing(); i < list.length; i++) {
    const w = list[i];
    stepsOf(realmGlobalOf(w)).applyOwnTraversals(false, false);
  }
};
// (…`all` every one queued: the page's ahead of a navigation planned with them, and those after a traversal that waited,
// which the host applied first — browser.rb `traverse_navigables_of`)
// (…`byHost` false: one moving a frame handed over at the navigation turn, behind the tasks already due — the host's
// drain applying them ahead of the navigations planned with them, which waits for its turn as theirs do)
hostSteps.applyOwnTraversals = (all = false, byHost = true) => applyTraversal(0, all, byHost);
// …and a task of their own again for those queued, whose tasks found them waiting on a traversal or a document since
// let go of — a flush's plan dropped (navigation_plan.rs `flushRestore`), a `javascript:` URL's document a location the
// flush planned replaced (browser.rb `commit_javascript_document`) — so none is left queued with no task to apply it.
hostSteps.requeueTraversals = () => queueTask(() => applyTraversal(0, true));
// …and the page's planned for the host (navigation_plan.rs `takeTraversal`).
hostSteps.takeTraversal = () => dom.takeTraversal();
hostSteps.traversalEnds = (takes) => dom.traversalEnds(takes);
// What the members do of the document and the navigable of the History they are called on, each in the realm that made it —
// its relevant realm, the one HTML's steps name whichever realm's member was called: `History.prototype.go.call(
// frame.contentWindow.history, 0)` reloads the frame (`slots.members`). What they throw is the member's own to: an
// exception is of the realm of the function called (Web IDL "create" a DOMException, in the current realm).
const members = {
  __proto__: null,
  active: () => dom.documentFullyActive(),
  // (…the steps of the page's session history, its frames' included: a push after a back drops the forward ones)
  length: () => dom.historyLength(),
  scrollRestoration: (history) => dom.historyScrollRestoration() ?? historyOf(history).scrollRestoration,
  setScrollRestoration(history, mode) {
    if (dom.historyScrollRestoration(mode === 'manual') === null) historyOf(history).scrollRestoration = mode;
  },
  traverse: (delta) => traverse(delta),
  // …the URL a pushState / replaceState given `url` makes the document's (null: it keeps its own), and why it may not
  // (`refused`, null: it may).
  rewritten(url) {
    const here = realmURL();
    if (url === null || url === '') return { url: url === null ? null : here, refused: null };
    const parsed = parseURL(url, apiBaseURL())?.href ?? null;
    if (parsed !== null && dom.urlCanRewrite(here, parsed)) return { url: parsed, refused: null };
    return { url: null, refused: `A history state object with URL '${parsed ?? url}' cannot be created in a document with origin '${documentOrigin()}' and URL '${here}'.` };
  },
  // …and that URL and the state made the document's, its entry a new one (`push`) or the current one's — where its `navigate`
  // event lets them.
  navigate(history, serialized, url, push) {
    if (navigationTold() && !fireNavigate({
      __proto__: null, type: push ? 'push' : 'replace', url: url ?? realmURL(), sameDocument: true, byUser: false, element: null, download: null, entryList: null, classicState: serialized
    })) return;
    this.update(history, serialized, url, push);
  },
  update(history, serialized, url, push) {
    historyOf(history).state = deserializeFromStorage(serialized);
    // (…recorded in the session history of its document's traversable — a frame's as its own navigable's entries, which
    // the top-level document's URL is not: an iframe'd SPA's pushState moves no window's — none while the document is
    // being unloaded, its URL and state its own all the same: session_history.rs `historyUpdate`)
    dom.historyUpdate(url ?? realmURL(), serialized, push);
    if (url !== null && typeof hostSteps.updateLocation === 'function') {
      hostSteps.updateLocation(url, true);
    }
    navigationEntriesUpdated(push ? 'push' : 'replace');
  }
};
const membersOf = (history) => historyOf(history).members;
// Every member of a History whose document is not fully active (a frame's removed, or navigated away from): a
// SecurityError, in the words of the member it is (HTML).
function fullyActive(history, words) {
  if (!membersOf(history).active()) {
    throw new DOMException(`${words}: May not use a History object associated with a Document that is not fully active`, 'SecurityError');
  }
}
const reading = (name) => `Failed to read the '${name}' property from 'History'`;
const running = (name) => `Failed to execute '${name}' on 'History'`;
const History = defineHistory({
  init(slots) {
    slots.state = null;
    slots.scrollRestoration = 'auto';
    slots.members = members;
  },
  get_length: (history) => { fullyActive(history, reading('length')); return membersOf(history).length(); },
  get_scrollRestoration: (history) => { fullyActive(history, reading('scrollRestoration')); return membersOf(history).scrollRestoration(history); },
  set_scrollRestoration: (history, mode) => {
    fullyActive(history, "Failed to set the 'scrollRestoration' property on 'History'");
    membersOf(history).setScrollRestoration(history, mode);
  },
  get_state: (history) => { fullyActive(history, reading('state')); return historyOf(history).state; },
  go: (history, delta) => { fullyActive(history, running('go')); membersOf(history).traverse(delta); },
  back: (history) => { fullyActive(history, running('back')); membersOf(history).traverse(-1); },
  forward: (history) => { fullyActive(history, running('forward')); membersOf(history).traverse(+1); },
  pushState: (history, data, _unused, url) => pushOrReplaceState(history, 'pushState', data, url),
  replaceState: (history, data, _unused, url) => pushOrReplaceState(history, 'replaceState', data, url)
});

export const history = new History(PLATFORM);
// …its document moved to a new URL for a navigation a `navigate` listener made one within the document (HTML "URL and history update steps").
realmHooks.updateHistoryEntry = (url, serialized, push) => members.update(history, serialized, url, push);
// …and its classic history API state made the one `serialized` holds (null for none): a fragment navigation's new entry
// has none (HTML "navigate to a fragment"), a traversal restores its entry's — null where it cannot be read back here
// (HTML "restore the history object state": StructuredDeserialize throwing).
export function setHistoryState(serialized) {
  let state = null;
  try {
    if (serialized != null) state = deserializeFromStorage(serialized);
  } catch (_) {}
  historyOf(history).state = state;
}
hostSteps.setHistoryState = setHistoryState;
// …and the driver's traversal of the page or of a window of this isolate (Capybara's `go_back` / `go_forward` in it):
// its session history traversed by `delta` as its `history.go(delta)` would — the user's back button is that algorithm's
// too (HTML "traverse the history by a delta").
hostSteps.traverseHistory = (delta, now = false) => traverse(delta, now);

// …a same-document traversal's (HTML "update document for history step application") — the engine's step, of this
// realm's document, or the host's for a frame (browser.rb `update_document_for_history_step`): its location the entry's
// URL, the state the entry keeps, then `popstate` with it, then — `hashchange`, its fragment moved — a `hashchange`
// queued. The entry it leaves, `from`, keeps where the document is scrolled to, and it is scrolled to where the one it
// goes to, `to`, did, a `popstate` handler reading the one it leaves still (document_scroll.rs; Chrome and Firefox).
hostSteps.updateForHistoryStep = function (url, serialized, hashchange, from, to) {
  const before = realmURL();
  dom.keepScroll(from);
  // (…read before its `popstate`, whose handler may push an entry of its own, which keeps where the document is now)
  const kept = dom.keptScroll(to);
  hostSteps.updateLocation(url);
  // (…an intercepted one's whatever its scroll restoration mode, an `auto` one's else: Chrome 159 and Firefox 162)
  // (…and where nothing has scrolled the document since: Chrome, Firefox but for what its handlers do at once)
  const suppressed = scrollSuppressed(() => { if (kept !== null) dom.restoreScroll(kept[0], kept[1], kept[3], kept[4]); });
  updateDocumentForHistoryStep(before, url, serialized, hashchange, 'traverse');
  if (!suppressed && kept !== null && !kept[2]) dom.restoreScroll(kept[0], kept[1]);
};
// …its steps once the document is at the entry's URL `url` (from `oldURL`), a traversal's or a fragment navigation's
// (location.js `navigatedToFragment`): the history's state the entry's (`serialized`; a fragment navigation's none),
// its `navigation`'s entries those of the navigation's `type`, `popstate` fired with it, and, `hashchange` — the fragment changed — a task queued on the DOM manipulation task source
// to fire one: after the script that navigated has run to completion (a listener added on the line after
// `location.hash = 'x'` hears it; Chrome and Firefox), and on the platform's task list, which no timer nesting clamps.
export function updateDocumentForHistoryStep(oldURL, url, serialized, hashchange, type) {
  setHistoryState(serialized);
  navigationEntriesUpdated(type);
  try {
    // (…its `state` the history's as it is, `undefined` too, which the event's init would make null)
    const event = new PopStateEvent('popstate');
    slotsOf(event, 'PopStateEvent').state = historyOf(history).state;
    fireEvent(globalThis, event);
  } catch (_) {}
  if (hashchange) queueTask(() => fireEvent(globalThis, new HashChangeEvent('hashchange', { __proto__: null, oldURL, newURL: url })));
}

