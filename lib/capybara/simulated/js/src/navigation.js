// The Navigation API (HTML §7.2.6), generated from its IDL: `window.navigation` — the session history entries its document's
// navigable has of its origin (`NavigationHistoryEntry`), its navigations by a script (`navigate()`, `traverseTo()`, …) and
// the `navigate` event of every navigation of it, whose listener may cancel it or make it one within the document
// (`intercept()`). The session history is the engine's, and what fires the event are its navigation algorithms
// (session_history/navigation_api.rs `fire`, `traversalDue`; history.js's pushState): what a listener decides, the
// transition that follows and the promises of a method's are here.
//
// Made as a realm first reads its `navigation`: until then nothing is told of a navigation, and no event is made until
// something listens for it.
import { newAbortSignal, signalAbort } from './abort.js';
import { DOMException, promiseAnswered } from './dom-exception.js';
import { realmURL } from './document-origin.js';
import {
  NO_ARGUMENTS, dom, hooksOf, hostSteps, listEach, listFilter, listFind, listFindIndex, listIndexOf, listLength, listMap, listPush,
  newList, pageList, realmGlobalOf, realmHooks, stepsOf
} from './engine.js';
import {
  ErrorEvent, Event, EventTarget, cleanUpAfterCallback, dispatchWithOnHandler, eventState, installEventHandlerAttrs, listenersOf
} from './events.js';
import { formDataOfEntries } from './form-data.js';
import { LAZY_INTERFACES, navigationAPIDefinitions } from './generated/bindings.js';
import { PART_HASH } from './generated/engine/url_ops.js';
import { interfacesMade, registerLazyInterfaces } from './interface-objects.js';
import { InternalSet, stringStartsWith } from './intrinsics.js';
import { ownRealm } from './own-realm.js';
import { apiBaseURL, errorInformation } from './platform-globals.js';
import { deserializeFromStorage, serializeForStorage } from './structured-clone.js';
import { scrollToFragment } from './target.js';
import { parseURL } from './url-parse.js';
import {
  IntrinsicPromise, PLATFORM, promiseResolvedWith, promiseThen, registerInterfacesMadeAsAsked, rejectedPromise, runningCallbacks, slotsOf
} from './webidl.js';

registerInterfacesMadeAsAsked(new InternalSet(LAZY_INTERFACES.navigationAPI), (name) => (o) => slotsOf(o, name) !== undefined);

let made = null;
const api = () => (made ??= makeInterfaces());
registerLazyInterfaces(LAZY_INTERFACES.navigationAPI, (name) => api().interfaces[name]);

// What the Navigation of this realm's Window keeps (`navigation()`, none until it is asked for): the entries it lists and which
// is the current one; the ongoing navigation (`Ongoing`), and the tracker of the method that began it; the trackers of the
// traversals methods asked for, by key; the transition of an intercepted one; its document's activation; and what was kept of
// where the entry an intercepted traversal went to was scrolled to.
let own = null;
const kept = (object) => reset({
  __proto__: null, object, entries: null, index: -1, ongoing: null, tracker: null, upcoming: null, transition: null, activation: undefined,
  intercepting: false
});
// …as its document is made, or a kept Window's next one is (dom-nodes.js `renewDocument`).
function reset(own) {
  own.entries = newList();
  own.index = -1;
  own.ongoing = null;
  own.tracker = null;
  own.upcoming = newList();
  own.transition = null;
  own.activation = undefined;
  own.intercepting = false;
  return own;
}
export function navigation() {
  if (own === null) {
    own = kept(new (api().interfaces.Navigation)(PLATFORM));
    dom.navigationMade();
    listEntries();
    activation();
  }
  return own.object;
}
realmHooks.renewNavigation = () => {
  if (own === null) return;
  reset(own);
  dom.navigationMade();
};
// …and that one, about to be parsed (bridge.entry.js `loadDocument`): the entries its navigation came to, and how.
realmHooks.navigationDocumentMade = () => {
  if (own === null) return;
  listEntries();
  activation();
};
// Whether this realm's navigations are told: a word's load where no realm of the agent has a `navigation`.
export const navigationTold = () => dom.navigationsMade[0] !== 0 && own !== null;
const listens = (target, type) => listenersOf(target)?.[type]?.length > 0;
const current = () => (own.index < 0 ? null : own.entries[own.index]);

// ── entries ──
// Those the engine has (`navigationEntries`: five values each), each the NavigationHistoryEntry it was before, by its ID,
// those no longer listed answered.
const ROW = 5;
function rowAt(values, at) {
  return { __proto__: null, id: values[at], key: values[at + 1], sameDocument: values[at + 2], url: values[at + 3], state: values[at + 4] };
}
const entryOf = (entry) => slotsOf(entry, 'NavigationHistoryEntry');
const entryOfRow = (row) => new (api().interfaces.NavigationHistoryEntry)(PLATFORM, row);
const listedAs = (id) => listFind(own.entries, (entry) => entryOf(entry).row.id === id);
function listEntries() {
  const values = dom.navigationDisabled() ? null : dom.navigationEntries();
  const before = own.entries, entries = newList();
  if (values !== null) {
    for (let at = 1; at < values.length; at += ROW) {
      const row = rowAt(values, at), entry = listedAs(row.id);
      if (entry !== undefined) entryOf(entry).row = row;
      listPush(entries, entry ?? entryOfRow(row));
    }
  }
  own.entries = entries;
  own.index = values === null ? -1 : values[0];
  return listFilter(before, (entry) => listIndexOf(entries, entry) === -1);
}
// HTML "update the navigation API entries for a same-document navigation": the document moved to another entry by a
// navigation of type `type`, which commits an intercepted one.
export function navigationEntriesUpdated(type) {
  if (type === 'push') tellPruned();
  if (!navigationTold() || own.index < 0) return;
  const from = current(), disposed = listEntries(), ongoing = own.ongoing, tracker = own.tracker;
  if (tracker !== null) committedTo(tracker, current());
  withoutCheckpoints(() => {
    entryChanged(type, from);
    fireDisposed(disposed);
    if (ongoing !== null) runHandlers(ongoing, tracker);
  });
}
const fireDisposed = (disposed) => listEach(disposed, (entry) => {
  if (listens(entry, 'dispose')) dispatchWithOnHandler(entry, new Event('dispose'));
});
// …and the documents of the traversable's other navigables told, each by a task of its own, that a navigation of this one's
// dropped the entries after the current one, theirs among them.
export function tellPruned() {
  if (dom.navigationsMade[0] === 0) return;
  for (let i = 0, realms = dom.navigationsPruned(); i < realms.length; i++) stepsOf(realmGlobalOf(realms[i]))?.navigationPruned();
}
hostSteps.navigationPruned = () => realmHooks.setTimeout(() => {
  if (own.index >= 0 && dom.documentFullyActive()) fireDisposed(listEntries());
}, 0);
function entryChanged(navigationType, from) {
  if (!listens(own.object, 'currententrychange')) return;
  const init = { __proto__: null, bubbles: false, cancelable: false, navigationType, from };
  dispatchWithOnHandler(own.object, new (api().interfaces.NavigationCurrentEntryChangeEvent)(PLATFORM, 'currententrychange', init));
}
// The state `bytes` holds, a copy of its own each time.
const stateOf = (bytes) => (bytes === null || bytes === undefined ? undefined : deserializeFromStorage(bytes));
// `steps` run as inside a script (HTML "prepare to run script"): no microtask between the callbacks they invoke, those of it
// after them all.
function withoutCheckpoints(steps) {
  const running = runningCallbacks();
  running.count++;
  try { steps(); } finally { running.count--; }
  cleanUpAfterCallback({ __proto__: null, checkpoint: undefined });
}
function invoked(callback, args) {
  let answer;
  withoutCheckpoints(() => { answer = promiseAnswered(callback, args); });
  return answer;
}
// HTML's "wait for all" of `promises`, one of them at least.
function waitForAll(promises, succeeded, failed) {
  let left = listLength(promises), rejected = false;
  listEach(promises, (promise) => {
    promiseThen(
      promise,
      () => { if (--left === 0) succeeded(); },
      (reason) => {
        if (rejected) return;
        rejected = true;
        failed(reason);
      }
    );
  });
}

// ── a method's tracker ──
// HTML's navigation API method tracker: its two promises, `pending` until the navigation's event takes it up.
function settleable() {
  const settle = { __proto__: null, promise: null, resolve: null, reject: null };
  settle.promise = new IntrinsicPromise((resolve, reject) => {
    settle.resolve = resolve;
    settle.reject = reject;
  });
  return settle;
}
const handled = (settle) => {
  promiseThen(settle.promise, undefined, () => {});
  return settle;
};
const newTracker = (key, info, state, pending) => ({
  __proto__: null, key, info, state, pending, entry: null, committed: settleable(), finished: handled(settleable())
});
const resultOf = (committed, finished) => ({ committed, finished });
const trackerResult = (tracker) => (tracker.pending ? refused(aborted()) : resultOf(tracker.committed.promise, tracker.finished.promise));
// An "early error result".
const refused = (e) => resultOf(rejectedPromise(e), rejectedPromise(e));
const aborted = (message = 'Navigation was aborted') => new DOMException(message, 'AbortError');
const invalidState = (message) => new DOMException(message, 'InvalidStateError');
const upcomingTo = (key) => listFind(own.upcoming, (tracker) => tracker.key === key) ?? null;
function cleanUp(tracker) {
  if (own.tracker === tracker) own.tracker = null;
  else own.upcoming = listFilter(own.upcoming, (upcoming) => upcoming !== tracker);
}
function committedTo(tracker, entry) {
  tracker.entry = entry;
  if (tracker.state !== null) {
    entryOf(entry).row.state = tracker.state;
    dom.navigationState(tracker.state, entryOf(entry).row.id);
  }
  tracker.committed.resolve(entry);
}
function rejectTracker(tracker, e) {
  tracker.committed.reject(e);
  tracker.finished.reject(e);
  cleanUp(tracker);
}
// The tracker of the `navigate()` or `reload()` under way, for the event of the navigation it began to take.
let begun = null;
function tracked(info, state, navigate) {
  const tracker = begun = newTracker(null, info, state, !dom.navigationDisabled());
  try { navigate(); } finally { if (begun === tracker) begun = null; }
  return trackerResult(tracker);
}
const notActive = (name) => (dom.documentFullyActive() && !dom.unloading(realmHooks.realmId()) ? null
  : invalidState(`Failed to execute '${name}' on 'Navigation': the document is not fully active, or is being unloaded.`));

// ── the ongoing navigation ──
// HTML's ongoing navigate event, with what its algorithms keep on it: its interception state (`none`, `intercepted`,
// `committed`, `scrolled`, `finished`), the handlers its listeners gave — and the event itself, where something listened.
const ongoingOf = (firing) => ({
  __proto__:         null,
  type:              firing.type,
  url:               firing.url,
  sameDocument:      firing.sameDocument,
  classicState:      firing.classicState ?? null,
  step:              firing.step ?? null,
  event:             null,
  signal:            null,
  // (…its NavigationDestination, and what that reads)
  destination:       null,
  goingTo:           null,
  aborted:           false,
  dispatching:       false,
  interception:      'none',
  precommitHandlers: newList(),
  handlers:          newList(),
  focusReset:        null,
  scroll:            null,
  // (…scrolls to where a traversal's entry was left)
  restoreScroll:     null
});
// HTML "inform the navigation API about aborting navigation": another begins, or it is stopped.
export function abortNavigation() {
  if (!navigationTold()) return;
  while (own.ongoing !== null) abortOngoing();
}
realmHooks.abortNavigation = abortNavigation;
function abortOngoing() {
  const ongoing = own.ongoing;
  own.intercepting = false;
  if (ongoing.dispatching) eventState(ongoing.event).canceled = true;
  abort(ongoing, aborted());
}
function abort(ongoing, reason) {
  own.ongoing = null;
  ongoing.aborted = true;
  if (ongoing.step !== null && ongoing.interception !== 'committed') tellFramesDeclined(ongoing.step);
  if (ongoing.signal !== null) signalAbort(ongoing.signal, reason);
  // (…its information taken before what the page's own handlers do to the error)
  const information = listens(own.object, 'navigateerror') ? errorInformation(reason) : null;
  if (own.tracker !== null) rejectTracker(own.tracker, reason);
  if (information !== null) dispatchWithOnHandler(own.object, new ErrorEvent('navigateerror', information));
  const transition = own.transition;
  if (transition === null) return;
  transition.committed.reject(reason);
  transition.finished.reject(reason);
  own.transition = null;
}
// …a top-level document's, of the traversal to step `step` it was to move by: the frames that one moved told that it comes to
// nothing.
function tellFramesDeclined(step) {
  const moved = dom.traversalFrames(step);
  for (let i = 0; i < moved.length; i += 2) stepsOf(realmGlobalOf(moved[i]))?.traversalDeclined(moved[i + 1]);
}
// …and "about child navigable destruction": its frame is removed.
hostSteps.navigableDestroyed = () => {
  if (own === null) return;
  abortNavigation();
  listEach(own.upcoming, (tracker) => rejectTracker(tracker, aborted()));
};

// HTML "fire a push/replace/reload navigate event" and "fire a download request navigate event": the navigation `firing` tells
// of, about to begin — whether it goes on: not canceled, nor made one within the document.
export function fireNavigate(firing) {
  if (!navigationTold()) return true;
  let tracker = firing.download === null ? begun : null;
  if (tracker !== null) begun = null;
  abortNavigation();
  const disabled = dom.navigationDisabled();
  if (disabled) {
    if (tracker !== null) tracker.pending = false;
    tracker = null;
  }
  if (!dom.documentFullyActive()) return false;
  if (disabled) return true;
  // (…an entry's state for the one a fragment or a reload makes of it)
  if (tracker !== null) firing.state = tracker.state;
  else if (firing.keepsState) firing.state = entryOf(current())?.row.state ?? null;
  const goesOn = fire(firing, tracker);
  // (…the state of the entry another document's navigation makes: a reload's entry keeps its own)
  if (goesOn && !firing.sameDocument && firing.download === null && firing.type !== 'reload') dom.navigationState(tracker === null ? null : tracker.state, null);
  return goesOn;
}
// …as the engine's algorithms begin one, of realm `realm`'s document (navigation_api.rs `fire`).
hostSteps.fireNavigate = (realm, type, url, sameDocument, byUser, element, download) => {
  if (realm !== realmHooks.realmId()) return stepsOf(realmGlobalOf(realm)).fireNavigate(realm, type, url, sameDocument, byUser, element, download);
  if (type === '') {
    abortNavigation();
    return true;
  }
  return fireNavigate({ __proto__: null, type, url, sameDocument, byUser, element, download, keepsState: sameDocument || type === 'reload', entryList: submitted });
};
// The entry list of the form whose submission is navigating this realm's document (`submissionNavigates`), as it does.
let submitted = null;
realmHooks.withSubmitted = (entryList, navigate) => {
  submitted = entryList;
  try { return navigate(); } finally { submitted = null; }
};
// The submission of a form of this realm's document (dom-nodes.js `recordFormSubmission`, which kept `id`) navigating realm
// `at`'s to `url`, as the host is about to make its request: whether it is to.
let submissions = newList(), submissionsKept = 0;
export function keepSubmission(element, entryList, byUser) {
  listPush(submissions, { __proto__: null, id: ++submissionsKept, element, entryList, byUser });
  return submissionsKept;
}
// (…those before it taken, or superseded)
hostSteps.submissionNavigates = (id, at, type, url, posts) => {
  const submission = listFind(submissions, (kept) => kept.id === id);
  submissions = listFilter(submissions, (kept) => kept.id > id);
  if (submission === undefined) return true;
  const source = () => dom.navigationBy(submission.element, submission.byUser);
  source();
  try {
    // (…a GET's to a fragment of the document it navigates is one within it, its entry list none's)
    if (!posts && stepsOf(realmGlobalOf(at)).fragmentNavigate(url, false)) return false;
    source();
    return hooksOf(realmGlobalOf(at)).withSubmitted(posts ? submission.entryList : null, () => dom.navigationFire(at, type, url));
  } finally {
    dom.navigationBy();
  }
};

// "Fire a traverse navigate event": the document about to move, or its navigable to another document's, to the entry of `values`
// (the engine's row, at `at`) — of step `step`, where it is the engine's to resume (`traversalDue`); by the user.
function fireTraverse(values, at, step, byUser) {
  abortNavigation();
  if (own.index < 0 || dom.navigationDisabled()) return true;
  const row = rowAt(values, at), entry = listedAs(row.id) ?? null;
  const tracker = upcomingTo(row.key);
  if (tracker !== null) cleanUp(tracker);
  const sameDocument = entry === null ? row.sameDocument : entryOf(entry).row.sameDocument;
  return fire({ __proto__: null, type: 'traverse', url: row.url ?? '', sameDocument, byUser, byBrowser: byUser, element: null, download: null, entryList: null, entry, state: entry === null ? null : row.state, step }, tracker);
}
hostSteps.fireTraverse = (id, byUser) => {
  if (!navigationTold()) return;
  const values = dom.traversalTarget(id);
  if (values !== null) fireTraverse(values, 0, null, byUser);
};
// …its entry's own `navigate` event never fired: the user kept a document it would unload.
hostSteps.traversalDeclined = (id) => {
  const values = navigationTold() ? dom.traversalTarget(id) : null;
  if (values !== null) rejectUpcoming(values[1], aborted('Navigation was aborted: a document was not to be unloaded.'));
};
function rejectUpcoming(key, e) {
  const tracker = upcomingTo(key);
  if (tracker !== null) rejectTracker(tracker, e);
}
// The traversals queued on this window's traversable that `applyTraversal(token, all)` is to apply (history.js), one at a time —
// `apply(token)` — each told to the document it moves within first, which may cancel it, or goes on with it itself.
export function eachTraversalDue(token, all, apply) {
  for (;;) {
    const due = dom.traversalDue(token, all);
    if (due === null) return;
    const what = due[0], number = due[1], realm = due[2], step = due[3], byUser = due[4];
    if (what === TRAVERSAL_GONE) {
      stepsOf(realmGlobalOf(realm))?.traversalGone(due[DUE_ROW]);
    } else {
      if (what === TRAVERSAL_FIRE && !stepsOf(realmGlobalOf(realm)).traversalNavigates(due, step, byUser)) dom.traversalDrop(number);
      else apply(number);
    }
    if (!all && number === token) return;
  }
}
const TRAVERSAL_FIRE = 0, TRAVERSAL_GONE = 2, DUE_ROW = 5;
hostSteps.traversalNavigates = (due, step, byUser) => !navigationTold() || fireTraverse(due, DUE_ROW, step, byUser);
hostSteps.traversalGone = (key) => {
  if (!navigationTold()) return;
  rejectUpcoming(key, invalidState('The entry is no longer in the session history, or is the current one already.'));
};

// HTML's "inner navigate event firing algorithm".
function fire(firing, tracker) {
  if (tracker !== null) {
    own.tracker = tracker;
    tracker.pending = false;
  }
  const traverses = firing.type === 'traverse';
  const ongoing = own.ongoing = ongoingOf(firing);
  dom.focusMoved();
  own.intercepting = false;
  if (listens(own.object, 'navigate')) {
    const here = realmURL();
    const fragments = firing.sameDocument && ongoing.classicState === null && dom.urlFragmentsDiffer(here, firing.url);
    ongoing.signal = newAbortSignal();
    ongoing.goingTo = { __proto__: null, url: firing.url, entry: firing.entry ?? null, sameDocument: firing.sameDocument, state: firing.state ?? null };
    ongoing.destination = api().destination(ongoing.goingTo);
    const event = ongoing.event = new (api().interfaces.NavigateEvent)(PLATFORM, 'navigate', {
      __proto__:           null,
      bubbles:             false,
      cancelable:          !traverses || (dom.documentTopLevel() && firing.sameDocument && (!firing.byBrowser || dom.historyAction(false))),
      navigationType:      firing.type,
      destination:         ongoing.destination,
      canIntercept:        dom.urlCanRewrite(here, firing.url) && (firing.sameDocument || !traverses),
      userInitiated:       firing.byUser,
      hashChange:          fragments,
      signal:              ongoing.signal,
      formData:            firing.entryList ? formDataOfEntries(firing.entryList) : null,
      downloadRequest:     firing.download,
      info:                tracker === null ? undefined : tracker.info,
      hasUAVisualTransition: false,
      sourceElement:       firing.element
    });
    eventState(event).ongoing = ongoing;
    ongoing.dispatching = true;
    const canceled = !dispatchWithOnHandler(own.object, event);
    ongoing.dispatching = false;
    if (canceled) {
      if (traverses) dom.historyAction(true);
      if (!ongoing.aborted) abortOngoing();
      return false;
    }
  }
  if (ongoing.interception !== 'none') {
    const committed = handled(settleable()), finished = handled(settleable());
    const object = api().transition(firing.type, current(), ongoing.destination, committed.promise, finished.promise);
    own.transition = { __proto__: null, committed, finished, object };
  }
  if (listLength(ongoing.precommitHandlers) === 0) {
    commit(ongoing, tracker);
  } else {
    const controller = api().precommitController(ongoing);
    const promises = listMap(ongoing.precommitHandlers, (handler) => invoked(handler, [controller]));
    waitForAll(promises, () => commit(ongoing, tracker), (reason) => failed(ongoing, reason));
  }
  return ongoing.interception === 'none';
}
// "Commit a navigate event".
function commit(ongoing, tracker) {
  if (!dom.documentFullyActive() || ongoing.aborted) return;
  const withinDocument = ongoing.interception !== 'none' || ongoing.sameDocument;
  withoutCheckpoints(() => {
    if (ongoing.interception !== 'none') {
      ongoing.interception = 'committed';
      if (ongoing.type === 'traverse') {
        own.intercepting = true;
        // (…a top-level document's, taken off the queue; a frame's goes on with the traversal that moves it)
        if (ongoing.step !== null) realmHooks.resumeTraversal(ongoing.step);
      } else if (ongoing.type === 'reload') {
        navigationEntriesUpdated('reload');
      } else {
        // (…its classic history state none where its event has none: Chrome 159 and Firefox 162, HTML keeping the current one's)
        realmHooks.updateHistoryEntry(ongoing.url, ongoing.classicState ?? serializeForStorage(null), ongoing.type === 'push');
      }
    }
    if (own.transition !== null) own.transition.committed.resolve();
    if (!withinDocument && tracker !== null) cleanUp(tracker);
  });
}
// The "navigate event intercept commit handler steps".
function runHandlers(ongoing, tracker) {
  const promises = listMap(ongoing.handlers, (handler) => invoked(handler, NO_ARGUMENTS));
  if (listLength(promises) === 0) listPush(promises, promiseResolvedWith(undefined));
  waitForAll(promises, () => {
    if (!dom.documentFullyActive() || ongoing.aborted) return;
    own.ongoing = null;
    finish(ongoing, true);
    if (tracker !== null) {
      tracker.finished.resolve(tracker.entry);
      cleanUp(tracker);
    }
    if (listens(own.object, 'navigatesuccess')) dispatchWithOnHandler(own.object, new Event('navigatesuccess'));
    if (own.transition !== null) own.transition.finished.resolve();
    own.transition = null;
  }, (reason) => failed(ongoing, reason));
}
// "Process navigate event handler failure".
function failed(ongoing, reason) {
  if (!dom.documentFullyActive() || ongoing.aborted) return;
  if (ongoing.interception !== 'intercepted') finish(ongoing, false);
  abort(ongoing, reason);
}
// "Finish" it: the focus reset and the document scrolled, unless its listeners have it otherwise.
function finish(ongoing, fulfilled) {
  const { interception } = ongoing;
  if (interception === 'none') return;
  if (interception !== 'intercepted') {
    if (!dom.focusMoved() && ongoing.focusReset !== 'manual') dom.resetFocus();
    if (fulfilled && interception === 'committed' && ongoing.scroll !== 'manual') scroll(ongoing);
  }
  ongoing.interception = 'finished';
}
// "Process scroll behavior".
function scroll(ongoing) {
  ongoing.interception = 'scrolled';
  if (ongoing.type === 'traverse') ongoing.restoreScroll?.();
  else scrollToFragment(dom.locationPart(PART_HASH), true);
}
// Whether the traversal this document is moved by is an intercepted one, whose scroll restoration `restore` waits for its
// handlers, or a listener's `scroll()` (HTML's "suppress normal scroll restoration during ongoing navigation").
export function scrollSuppressed(restore) {
  if (!navigationTold() || !own.intercepting) return false;
  if (own.ongoing !== null) own.ongoing.restoreScroll = restore;
  return true;
}

function activation() {
  if (own.activation !== undefined) return own.activation;
  const values = dom.navigationDisabled() ? null : dom.navigationActivation();
  if (values === null) return (own.activation = null);
  own.activation = activationOf(values);
  return own.activation;
}
// …of the engine's `values` (`navigationActivation`): the entry it left one of those listed, or — replaced — one of its own.
function activationOf(values) {
  const listed = (at) => listedAs(values[at]);
  const from = !values[1] ? null : listed(2) ?? (values[0] === 'replace' ? entryOfRow(rowAt(values, 2)) : null);
  return api().activation(from, listed(2 + ROW) ?? entryOfRow(rowAt(values, 2 + ROW)), values[0]);
}
// HTML "fire the pageswap event" at this realm's window, its document about to be unloaded as its navigable goes on to another.
realmHooks.firePageSwap = () => {
  tellPruned();
  if (!dom.pageSwaps()) return;
  const viewTransition = realmHooks.viewTransitions.outbound();
  if (listens(globalThis, 'pageswap')) {
    navigation();
    const values = own.index < 0 ? null : dom.navigationActivation();
    const init = { __proto__: null, bubbles: false, cancelable: false, activation: values === null ? null : activationOf(values), viewTransition };
    dispatchWithOnHandler(globalThis, new (api().interfaces.PageSwapEvent)(PLATFORM, 'pageswap', init));
  }
  if (viewTransition !== null) realmHooks.viewTransitions.handOn(viewTransition);
};

// ── the interfaces ──
function makeInterfaces() {
  const {
    definePageSwapEvent, defineNavigation, defineNavigationHistoryEntry, defineNavigationTransition, defineNavigationActivation,
    defineNavigationDestination, defineNavigationPrecommitController, defineNavigateEvent, defineNavigationCurrentEntryChangeEvent
  } = navigationAPIDefinitions();
  // (…a member of an object of another realm's run in its own: own-realm.js)
  const REALM = {};
  const ofOwnRealm = (name, members) => ownRealm(REALM, name, (o) => slotsOf(o, name), members);
  const serialized = (state, prefix) => serializeForStorage(state, prefix);

  const Navigation = defineNavigation(EventTarget, ofOwnRealm('Navigation', {
    init(slots) { slots.realm = REALM; },
    installEventHandlers: installEventHandlerAttrs,
    entries() {
      const entries = pageList();
      if (dom.documentFullyActive()) listEach(own.entries, (entry) => { listPush(entries, entry); });
      return entries;
    },
    get_currentEntry: () => (dom.documentFullyActive() ? current() : null),
    get_transition: () => (own.transition === null ? null : own.transition.object),
    get_activation: activation,
    get_canGoBack: () => dom.documentFullyActive() && own.index > 0,
    get_canGoForward: () => dom.documentFullyActive() && own.index >= 0 && own.index < listLength(own.entries) - 1,
    updateCurrentEntry(self, options) {
      const words = "Failed to execute 'updateCurrentEntry' on 'Navigation': ";
      const entry = dom.documentFullyActive() ? current() : null;
      if (entry === null) throw invalidState(`${words}the document has no current entry.`);
      const state = serialized(options.state, words);
      entryOf(entry).row.state = state;
      dom.navigationState(state, entryOf(entry).row.id);
      entryChanged(null, entry);
    },
    navigate(self, url, options) {
      const words = "Failed to execute 'navigate' on 'Navigation': ";
      const parsed = parseURL(url, apiBaseURL())?.href ?? null;
      if (parsed === null) return refused(new DOMException(`${words}'${url}' is not a valid URL.`, 'SyntaxError'));
      if (stringStartsWith(parsed, 'javascript:')) return refused(new DOMException(`${words}a javascript: URL is not one it navigates to.`, 'NotSupportedError'));
      if (options.history === 'push' && dom.documentInitial()) {
        return refused(new DOMException(`${words}a navigation of the initial about:blank replaces it.`, 'NotSupportedError'));
      }
      let state;
      try { state = serialized(options.state, words); } catch (e) { return refused(e); }
      const refusal = notActive('navigate');
      if (refusal !== null) return refused(refusal);
      return tracked(options.info, state, () => dom.navigationNavigate(parsed, options.history));
    },
    reload(self, options) {
      const words = "Failed to execute 'reload' on 'Navigation': ";
      let state = null;
      try {
        if (options.state !== undefined) state = serialized(options.state, words);
        else state = current() === null ? null : entryOf(current()).row.state;
      } catch (e) { return refused(e); }
      const refusal = notActive('reload');
      if (refusal !== null) return refused(refusal);
      return tracked(options.info, state, () => dom.reloadDocument());
    },
    traverseTo: (self, key, options) => traversal('traverseTo', listFindIndex(own.entries, (entry) => entryOf(entry).row.key === key), options),
    back: (self, options) => traversal('back', own.index - 1, options),
    forward: (self, options) => traversal('forward', own.index < 0 ? -1 : own.index + 1, options)
  }));
  // "Perform a navigation API traversal", to the entry at `index` of those listed.
  function traversal(name, index, options) {
    if (index < 0 || own.index < 0 || index >= listLength(own.entries)) {
      return refused(invalidState(`Failed to execute '${name}' on 'Navigation': there is no such entry.`));
    }
    const refusal = notActive(name);
    if (refusal !== null) return refused(refusal);
    const entry = own.entries[index], key = entryOf(entry).row.key;
    if (index === own.index) return resultOf(promiseResolvedWith(entry), promiseResolvedWith(entry));
    const asked = upcomingTo(key);
    if (asked !== null) return trackerResult(asked);
    const tracker = newTracker(key, options.info, null, false);
    listPush(own.upcoming, tracker);
    // (…one its sandboxing disallows rejected by a task, as the queue's steps come to it)
    if (!realmHooks.traverseToEntry(index)) {
      realmHooks.setTimeout(() => rejectUpcoming(key, new DOMException(`Failed to execute '${name}' on 'Navigation': the document's sandboxing does not let it navigate what the traversal moves.`, 'SecurityError')), 0);
    }
    return trackerResult(tracker);
  }

  const read = (entry, value, none) => (dom.documentFullyActive() ? value(entryOf(entry).row) : none);
  const NavigationHistoryEntry = defineNavigationHistoryEntry(EventTarget, ofOwnRealm('NavigationHistoryEntry', {
    init(slots, row) {
      slots.realm = REALM;
      slots.row = row;
    },
    installEventHandlers: installEventHandlerAttrs,
    get_url: (entry) => read(entry, (row) => row.url, ''),
    get_key: (entry) => read(entry, (row) => row.key, ''),
    get_id: (entry) => read(entry, (row) => row.id, ''),
    get_index: (entry) => read(entry, () => listIndexOf(own.entries, entry), -1),
    get_sameDocument: (entry) => read(entry, (row) => row.sameDocument, false),
    getState: (entry) => read(entry, (row) => stateOf(row.state), undefined)
  }));

  const Transition = defineNavigationTransition({
    init(slots, type, from, to, committed, finished) {
      slots.type = type;
      slots.from = from;
      slots.to = to;
      slots.committed = committed;
      slots.finished = finished;
    },
    get_navigationType: (slots) => slots.type,
    get_from: (slots) => slots.from,
    get_to: (slots) => slots.to,
    get_committed: (slots) => slots.committed,
    get_finished: (slots) => slots.finished
  });
  const Activation = defineNavigationActivation({
    init(slots, from, entry, type) {
      slots.from = from;
      slots.entry = entry;
      slots.type = type;
    },
    get_from: (slots) => slots.from,
    get_entry: (slots) => slots.entry,
    get_navigationType: (slots) => slots.type
  });
  const ofEntry = (slots, value, none) => (slots.to.entry === null ? none : read(slots.to.entry, value, none));
  const Destination = defineNavigationDestination({
    init(slots, to) { slots.to = to; },
    get_url: (slots) => slots.to.url,
    get_key: (slots) => ofEntry(slots, (row) => row.key, ''),
    get_id: (slots) => ofEntry(slots, (row) => row.id, ''),
    get_index: (slots) => ofEntry(slots, () => listIndexOf(own.entries, slots.to.entry), -1),
    get_sameDocument: (slots) => slots.to.sameDocument,
    getState: (slots) => stateOf(slots.to.state)
  });

  // …the event's: its "shared checks" for what an operation of it does.
  function checked(state, words) {
    if (!dom.documentFullyActive()) throw invalidState(`${words}the document is not fully active.`);
    if (!state.isTrusted || state.ongoing === undefined) throw new DOMException(`${words}the event was made by a script.`, 'SecurityError');
    if (state.canceled) throw invalidState(`${words}the event has been canceled.`);
    return state.ongoing;
  }
  const NavigateEvent = defineNavigateEvent(Event, {
    intercept(state, options) {
      const words = "Failed to execute 'intercept' on 'NavigateEvent': ";
      const ongoing = checked(state, words);
      if (!state.canIntercept) throw new DOMException(`${words}the navigation cannot be intercepted.`, 'SecurityError');
      if (!ongoing.dispatching) throw invalidState(`${words}the event is not being dispatched.`);
      if (options.precommitHandler !== undefined) {
        if (!state.cancelable) throw invalidState(`${words}a precommitHandler takes a cancelable event.`);
        listPush(ongoing.precommitHandlers, options.precommitHandler);
      }
      ongoing.interception = 'intercepted';
      if (options.handler !== undefined) listPush(ongoing.handlers, options.handler);
      if (options.focusReset !== undefined) ongoing.focusReset = options.focusReset;
      if (options.scroll !== undefined) ongoing.scroll = options.scroll;
    },
    scroll(state) {
      const words = "Failed to execute 'scroll' on 'NavigateEvent': ";
      const ongoing = checked(state, words);
      if (ongoing.interception !== 'committed') throw invalidState(`${words}the navigation has not committed, or has scrolled already.`);
      scroll(ongoing);
    }
  });
  const intercepted = (slots, words) => {
    const ongoing = checked(eventState(slots.ongoing.event), words);
    if (ongoing.interception !== 'intercepted') throw invalidState(`${words}the navigation has committed already.`);
    return ongoing;
  };
  const Controller = defineNavigationPrecommitController({
    init(slots, ongoing) { slots.ongoing = ongoing; },
    redirect(slots, url, options) {
      const words = "Failed to execute 'redirect' on 'NavigationPrecommitController': ";
      const ongoing = intercepted(slots, words), state = eventState(ongoing.event);
      if (ongoing.type !== 'push' && ongoing.type !== 'replace') throw invalidState(`${words}a ${ongoing.type} navigation goes to its own entry.`);
      const parsed = parseURL(url, apiBaseURL())?.href ?? null;
      if (parsed === null) throw new DOMException(`${words}'${url}' is not a valid URL.`, 'SyntaxError');
      if (!dom.urlCanRewrite(realmURL(), parsed)) throw new DOMException(`${words}the document cannot have its URL made '${parsed}'.`, 'SecurityError');
      if (options.history !== 'auto') ongoing.type = state.navigationType = options.history;
      if (options.state !== undefined) {
        const bytes = serialized(options.state, words);
        ongoing.goingTo.state = bytes;
        if (own.tracker !== null) own.tracker.state = bytes;
      }
      ongoing.url = ongoing.goingTo.url = parsed;
      if (options.info !== undefined) state.info = options.info;
    },
    addHandler(slots, handler) {
      listPush(intercepted(slots, "Failed to execute 'addHandler' on 'NavigationPrecommitController': ").handlers, handler);
    }
  });

  return {
    interfaces: interfacesMade({
      __proto__: null,
      Navigation,
      NavigationHistoryEntry,
      NavigateEvent,
      NavigationTransition: Transition.interface,
      NavigationActivation: Activation.interface,
      NavigationDestination: Destination.interface,
      NavigationPrecommitController: Controller.interface,
      NavigationCurrentEntryChangeEvent: defineNavigationCurrentEntryChangeEvent(Event),
      PageSwapEvent: definePageSwapEvent(Event)
    }),
    transition: Transition.create,
    activation: Activation.create,
    destination: Destination.create,
    precommitController: Controller.create
  };
}
