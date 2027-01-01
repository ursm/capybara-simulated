// CSS View Transitions 1 and 2: the ViewTransition objects of this realm's document and the steps they go through — the
// promises, the update callbacks and the order of them here, what is captured, the tree of pseudo-elements and its styles the
// engine's (view_transitions.rs `vt*`). Of level 2 what Chrome and Firefox both ship: the types and the cross-document
// transitions, not the element-scoped transitions, `waitUntil()` or `transitionRoot`, Chrome's alone.
import { defineViewTransition, defineViewTransitionTypeSet } from './generated/bindings.js';
import { RENDER_FRAMES } from './generated/engine/timers.js';
import { FRAME_ANIMATES, FRAME_FAILED } from './generated/engine/view_transitions.js';
import { DOMException, promiseAnswered } from './dom-exception.js';
import { dom, listEach, listPush, membersOf, newList, realmHooks } from './engine.js';
import { InternalSet } from './intrinsics.js';
import { ownRealm } from './own-realm.js';
import { cancelTask, platformDateNow, queueTask } from './timers.js';
import { IntrinsicPromise, NO_ARGUMENTS, PLATFORM, callbackRetired, promiseThen, rejectedPromise, resolvedPromise, slotsOf } from './webidl.js';

// The phases of a transition, in their order.
const PENDING_CAPTURE = 0, UPDATE_CALLBACK_CALLED = 1, ANIMATING = 2, DONE = 3;
// How long an update callback's promise is waited for, and a page's `pageswap` listeners may take (the "implementation-defined
// duration" of §7.4 and of level 2 §12.5.1.2): Chrome's 4 s.
const UPDATE_TIMEOUT = 4000;

// The document's active view transition, and its update callback queue.
let active = null;
let queue = newList();

const stateOf = (transition) => slotsOf(transition, 'ViewTransition');
const nothing = () => {};
const aborted = (why) => new DOMException(`Transition was skipped. ${why}`, 'AbortError');
const timedOut = () => new DOMException('Transition was aborted because of timeout in DOM update', 'TimeoutError');
const NOT_CAPTURED = 'The old state could not be captured: a view-transition-name is used twice, or the document has no element';
const invalidState = (why) => new DOMException(`Transition was aborted because of invalid state. ${why}`, 'InvalidStateError');

// A transition's types (level 2 §3.3): a live set, which its document's `:active-view-transition-type()` goes by.
const ViewTransitionTypeSet = defineViewTransitionTypeSet({
  init(slots, transition, types) {
    slots.transition = transition;
    slots.set = new InternalSet();
    listEach(types, (type) => { slots.set.add(type); });
  },
  setOf: (types) => slotsOf(types, 'ViewTransitionTypeSet').set,
  setChanged(types) {
    const { transition } = slotsOf(types, 'ViewTransitionTypeSet');
    if (stateOf(transition).current() === transition) stateOf(transition).dom.vtTypes(typesOf(transition));
  }
});
const typesOf = (transition) => membersOf(slotsOf(stateOf(transition).types, 'ViewTransitionTypeSet').set);

const REALM = {};
const ViewTransition = defineViewTransition(ownRealm(REALM, 'ViewTransition', stateOf, {
  init(slots, update, types) {
    slots.realm = REALM;
    slots.dom = dom;
    slots.current = () => active;
    slots.phase = PENDING_CAPTURE;
    slots.update = update;
    slots.timeout = 0;
    // (…when its document was left, a cross-document one's of the old document)
    slots.left = null;
    listEach(['updateCallbackDone', 'ready', 'finished'], (name) => {
      slots[name] = new IntrinsicPromise((resolve, reject) => { slots[`${name}Settles`] = { resolve, reject }; });
    });
    // (…what the steps here wait for of the update callback done promise, which nothing of theirs handles: a callback's
    // rejection is the page's to handle there, and on the finished promise, which the text marks as handled and neither
    // Chrome nor Firefox does)
    slots.called = new IntrinsicPromise((resolve, reject) => { slots.calledSettles = { resolve, reject }; });
    promiseThen(slots.called, undefined, nothing);
    slots.types = new ViewTransitionTypeSet(PLATFORM, slots.owner, types);
  },
  skipTransition(transition) {
    if (stateOf(transition).phase !== DONE) skip(transition, aborted('skipTransition() called'));
  }
}));

// `document.startViewTransition()`, of this realm's document — where it is `shown`: skipped at once where it is hidden, or is
// no window's, or no longer one's (an AbortError: the WPT, and Chrome's; the text knows of no such document).
function start(update, types, shown) {
  const transition = new ViewTransition(PLATFORM, update, types);
  if (!shown) {
    skip(transition, dom.documentFullyActive() ? invalidState('The document is hidden') : aborted('The document is no longer active'));
    return transition;
  }
  if (active !== null) skip(active, aborted('New ViewTransition started'));
  active = transition;
  dom.vtBegin(typesOf(transition));
  return transition;
}
// The cross-document transition this realm's document begins as its navigable goes on to another (level 2 §12.5.1), and hands
// on once its `pageswap` is fired: null for none.
function outbound() {
  const types = dom.vtOutbound();
  if (types === null) return null;
  if (active !== null) skip(active, aborted('New ViewTransition started'));
  active = new ViewTransition(PLATFORM, null, types);
  stateOf(active).left = platformDateNow();
  dom.vtBegin(types);
  return active;
}
function handOn(transition) {
  // (…captured in a rendering update, which the animation frame callbacks come first in)
  if (active === transition) realmHooks.renderStep(RENDER_FRAMES);
  if (active !== transition) return;
  if (platformDateNow() - stateOf(transition).left >= UPDATE_TIMEOUT) skip(transition, timedOut());
  else if (!dom.vtHandOn()) skip(transition, invalidState(NOT_CAPTURED));
}
// …and the one it goes on with as it is revealed (§12.5.2), activated once its `pagereveal` is fired.
function inbound() {
  const types = dom.vtInbound();
  if (types === null) return null;
  active = new ViewTransition(PLATFORM, null, types);
  stateOf(active).phase = UPDATE_CALLBACK_CALLED;
  settleCalled(stateOf(active), 'resolve');
  return active;
}
realmHooks.viewTransitions = { start, active: () => active, outbound, handOn, inbound, reveal: activate };

// "Perform pending transition operations", a step of the rendering update.
realmHooks.performViewTransition = () => {
  if (active === null) return;
  const { phase } = stateOf(active);
  if (phase === PENDING_CAPTURE) setUp(active);
  else if (phase === ANIMATING) handleFrame(active);
};
function setUp(transition) {
  flushUpdateCallbacks();
  // (…a callback of an earlier one's may have skipped this)
  if (active !== transition) return;
  if (!dom.vtCapture()) return skip(transition, invalidState(NOT_CAPTURED));
  queueTask(() => {
    if (stateOf(transition).phase === DONE) return;
    scheduleUpdateCallback(transition);
    flushUpdateCallbacks();
  });
}
function scheduleUpdateCallback(transition) {
  listPush(queue, transition);
  // (…a document no longer active, or being left, has no more tasks run)
  if (dom.documentFullyActive() && stateOf(transition).left === null) queueTask(flushUpdateCallbacks);
  else promiseThen(resolvedPromise(), flushUpdateCallbacks);
}
// (…the list as it grows: a callback that skips a transition whose own has not been called adds it)
function flushUpdateCallbacks() {
  for (let i = 0; i < queue.length; i++) callUpdateCallback(queue[i]);
  if (queue.length > 0) queue = newList();
}
function callUpdateCallback(transition) {
  const s = stateOf(transition);
  if (s.phase !== DONE) s.phase = UPDATE_CALLBACK_CALLED;
  promiseThen(updated(s.update), () => {
    settleCalled(s, 'resolve');
    activate(transition);
  }, (reason) => {
    settleCalled(s, 'reject', reason);
    if (s.phase === DONE) return;
    // (…whose rejection the update callback done promise's says already)
    promiseThen(s.ready, undefined, nothing);
    skip(transition, reason);
  });
  if (s.phase === DONE) return;
  s.timeout = queueTask(() => {
    s.timeout = 0;
    if (s.phase !== DONE) skip(transition, timedOut());
  }, UPDATE_TIMEOUT);
}
// …the answer of `update`: an AbortError where it is of a realm gone since (Chrome; Firefox answers nothing).
function updated(update) {
  if (update === null) return resolvedPromise();
  return callbackRetired(update) ? rejectedPromise(aborted('The document of the update callback is gone')) : promiseAnswered(update, NO_ARGUMENTS);
}
function settleCalled(s, how, reason) {
  s.updateCallbackDoneSettles[how](reason);
  s.calledSettles[how](reason);
}
function callbackAnswered(s) {
  cancelTask(s.timeout);
  s.timeout = 0;
}
function activate(transition) {
  const s = stateOf(transition);
  if (s.phase === DONE) return;
  callbackAnswered(s);
  if (!dom.vtActivate()) return skip(transition, invalidState('The new state could not be captured'));
  s.phase = ANIMATING;
  s.readySettles.resolve();
}
function handleFrame(transition) {
  const state = dom.vtFrame();
  if (state === FRAME_FAILED) return skip(transition, invalidState('The new state is no longer rendered'));
  if (state === FRAME_ANIMATES) return;
  const s = stateOf(transition);
  s.phase = DONE;
  clear();
  s.finishedSettles.resolve();
}
function clear() {
  active = null;
  dom.vtClear();
}
// "Skip the view transition" `transition` with reason `reason`.
function skip(transition, reason) {
  const s = stateOf(transition);
  if (s.phase === PENDING_CAPTURE) scheduleUpdateCallback(transition);
  callbackAnswered(s);
  if (active === transition) clear();
  s.phase = DONE;
  s.readySettles.reject(reason);
  promiseThen(s.called, () => { s.finishedSettles.resolve(); }, s.finishedSettles.reject);
}
// "View transition page-visibility change steps", as the document is hidden — of one being left, which has no more tasks, at once.
realmHooks.viewTransitionHidden = () => {
  if (active === null) return;
  const steps = () => { if (active !== null) skip(active, invalidState('The document was hidden')); };
  if (dom.unloading(realmHooks.realmId())) steps();
  else queueTask(steps);
};
