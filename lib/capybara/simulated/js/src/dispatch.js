// DOM4 capture / target / bubble event dispatch walk.
//
// `dispatchEvent(target, event)` walks the ancestor path, fires
// window listeners at capture + bubble, runs target listeners, and —
// where mutation records are queued — their delivery as a microtask.
// HTML event-handler IDL attributes (`el.onclick = fn`, inline
// `onclick="…"`, `document.onkeydown`) are ordinary registered
// listeners (events.js), so they fire in registration order alongside
// addEventListener listeners — this walk has no separate on-handler pass.
//
// `dispatchEventForUserAction(target, event)` shares the same walk, the
// event trusted. Per HTML "clean up after running script", a microtask
// checkpoint follows every listener where the JS execution context stack
// is then empty (events.js `cleanUpAfterCallback`): a user's action, the
// host's, has no script beneath its listeners, so the checkpoint runs; a
// script's `dispatchEvent` — or `click()`, or the testdriver shim's
// actions — keeps the caller's frame on the stack, and none does.
// Glimmer/Ember's Backburner autorun is a `Promise.resolve().then`
// microtask — without the drain its `OnModifier` destructor can't remove
// an ancestor's listener before bubble reaches it, and `updateIndex(...)`
// leaks into the parent click handler (the Discourse
// `admin_editing_objects_typed_theme_setting_spec.rb:100` chain).
//
// A click's activation (dom-nodes `activationBehavior`) is this walk's, however
// the click came — a script's `click()` or `dispatchEvent`, the user's — so it
// is ONE algorithm: file-saver's `saveAs` dispatches a MouseEvent at an
// `<a download>`, whose download Ruby's drain then saves.

import { hasObservers, queueMutationObserverMicrotask } from './mutation-observer.js';
import { fireWindowListeners }                         from './window-events.js';
import {
  dispatchWithOnHandler, eventPathOf, eventState, invokeEntries, isNodeTarget, legacyTypeOf, listenerStoresOf, listenersOf,
  nodesListenTo, nodeStoresGen,
  NO_STORES, perRealmCurrentEvent, retargetTouches, setNodeDispatch, touchTargetNodes,
  setRetargeter, Event as GlobalEvent
} from './events.js';
import { appendTo, blankList, interfaceCheck, listAppended } from './webidl.js';
import { activationBehavior, hasShadowRoots, boundaryNid, legacyCanceledActivation, legacyPreActivation } from './dom-nodes.js';
import { DOMException } from './dom-exception.js';
import { nidOf, nodeTypeOf } from './node-identity.js';
import { layoutForPress, realmMember } from './native-query-shadow.js';
import { defaultViewOf } from './document-state.js';
import { dom, hooksOf, hostSteps, listBuild, listSome, newList, pageList } from './engine.js';
import { InternalSet, typedArrayLength } from './intrinsics.js';
import { STEP_IN_SHADOW, STEP_AT_TARGET } from './generated/engine/event_path.js';

// Fire the activation-behaviour `input` then `change` on a checkbox/radio whose
// checkedness just changed. Both are dispatched by the UA (the activation
// behaviour) → TRUSTED, even when the triggering click was a script `.click()` /
// untrusted dispatchEvent; `input` is a plain Event, composed and (like `change`)
// NOT cancelable — HTML's "fire an event named input … with the bubbles and
// composed attributes initialized to true" (Chrome and Firefox: no InputEvent).
// The caller decides WHEN to fire (a click's activation, dom-nodes
// `activationBehavior`; a key's toggle).
export function fireCheckableActivation(node) {
  try { fireEvent(node, new GlobalEvent('input', { __proto__: null, bubbles: true, cancelable: false, composed: true })); } catch (_) {}
  try { fireEvent(node, new GlobalEvent('change', { __proto__: null, bubbles: true, cancelable: false })); } catch (_) {}
}

export function dispatchEvent(target, event) {
  // Internal dispatch helper. It does NOT set `isTrusted` — most internal
  // callers fire script-equivalent synthetic events (el.click(), requestSubmit,
  // …) that must stay untrusted (the event keeps its constructed default,
  // false). The few genuinely UA-fired events that must be trusted set
  // `eventState(event).isTrusted = true` at their own call site before dispatching (or use
  // dispatchEventForUserAction / dispatchTrusted). The validation throw
  // mirrors the IDL method (an event already mid-dispatch or never initialized
  // → InvalidStateError); UA callers pass fresh events.
  const state = event && eventState(event);
  if (state && (state.dispatchFlag || state.initialized === false)) {
    throw new DOMException(
      "The event is already being dispatched, or has not been initialized.", "InvalidStateError");
  }
  return walkPath(target, event);
}

// Public EventTarget.dispatchEvent(event) IDL method (DOM-node targets). Per
// the DOM "dispatchEvent" steps, re-dispatching sets the event's isTrusted to
// false — a previously trusted (UA-fired) event becomes untrusted once script
// redispatches it. (…`checkpoint` the one its listeners take: none for the
// IDL method's, a script's — events.js `cleanUpAfterCallback`)
export function dispatchEventPublic(target, event, checkpoint) {
  const state = event && eventState(event);
  if (state && (state.dispatchFlag || state.initialized === false)) {
    throw new DOMException(
      "The event is already being dispatched, or has not been initialized.", "InvalidStateError");
  }
  if (state) state.isTrusted = false;
  return walkPath(target, event, checkpoint);
}
setNodeDispatch(dispatchEventPublic);

// HTML "fire an event": the UA's own, trusted, dispatched by the steps — never through a `dispatchEvent` a page may have
// replaced, nor reporting it untrusted as a script's dispatch does. A node's over its tree; the window's or any other
// target's flat. Returns whether it was not canceled.
export function fireEvent(target, event) {
  if (!isNodeTarget(target)) return dispatchWithOnHandler(target, event);
  eventState(event).isTrusted = true;
  return dispatchEvent(target, event);
}
// …one the engine's algorithms fire, of the Event interface, that does not bubble — a dialog's or a CloseWatcher's
// `cancel` and `close` (close_watchers.rs `fire_simple_event`): whether it was not canceled.
hostSteps.fireSimpleEvent = realmMember('fireSimpleEvent', (target, type, cancelable) => {
  const event = new GlobalEvent(type, { __proto__: null, bubbles: false, cancelable });
  try { fireEvent(target, event); } catch (_) {}
  return !eventState(event).canceled;
});

// The events of a user's action (a Ruby-driven click / key / drop): trusted, and drained of microtasks
// between listeners where no script plays it (this file's head). A UI event of one is the UA's for the window the user acts in — its view that window, so
// its page position reads that window's scroll once dispatched too — and composed, but for the enter / leave ones
// (UI Events' and Pointer Events' tables), so a document's listener outside a shadow tree sees a click inside it.
const ENTER_LEAVE = new InternalSet(['mouseenter', 'mouseleave', 'pointerenter', 'pointerleave']);
// (…an event of an interface told by its brand, never `instanceof`, which a page's Symbol.hasInstance answers)
let uiEventTest = null, mouseEventTest = null;
const isUIEvent    = (event) => (uiEventTest ??= interfaceCheck('UIEvent'))(event);
const isMouseEvent = (event) => (mouseEventTest ??= interfaceCheck('MouseEvent'))(event);
export function dispatchEventForUserAction(target, event) {
  const state = eventState(event);
  state.isTrusted = true;
  // (…the activation notification steps first, where it is an activation triggering input event: user_activation.rs)
  dom.userInputNotify(state.type, state.key ?? '', state.pointerType ?? '');
  if (isUIEvent(event)) {
    state.view = globalThis;
    state.composed = !ENTER_LEAVE.has(state.type);
  }
  // (…a user's press and release light-dismissing the popovers and the dialogs they fall outside — HTML's pointer event
  // hook — ahead of the event, as Firefox does and WPT light-dismiss-event-ordering has it: neither HTML nor Pointer
  // Events says when, and Chrome dismisses at the click)
  if (state.type === 'pointerdown' || state.type === 'pointerup') {
    layoutForPress(target);
    dom.lightDismiss(target, state.type === 'pointerdown', state.clientX ?? 0, state.clientY ?? 0);
  }
  return walkPath(target, event);
}

// (…and the driver's own grant of it, `test_driver.bless`, on whichever window it names)
hostSteps.activationNotify = () => dom.activationNotify();

function walkPath(target, event, checkpoint = undefined) {
  const state = eventState(event);
  const priorTarget = state.target;
  state.target = target;
  state.dispatchFlag = true;   // re-dispatching this event mid-flight → InvalidStateError
  state.checkpoint = checkpoint;
  // `path` is the ordered list of nodes the event visits, target -> top
  // (window is fired separately below). `structs` (shadow case only) holds
  // each path node's DOM "event path" struct {sat, rel, flags}, at its index
  // — the per-listener shadow-adjusted target, retargeted relatedTarget,
  // and the flags composedPath() and `window.event` need.
  let path, pathStores = null, pathStoresGen = 0;   // (…the stores along it, where the engine handed them over with it)
  let structs = null;            // only when a shadow exists
  let topSat = target;           // shadow-adjusted target the window listeners see
  let windowRel;                 // relatedTarget retargeted against the window
  // The rest of the dispatch's plan, the engine's with the path (event_path.rs `path_plan`): where its bubbling ends —
  // a `submit` or `reset` at the first ancestor `<form>` — whether it goes on to a Window, and DOM "clearTargets".
  const formStop = state.type === 'submit' || state.type === 'reset';
  let bubbleEnd, toWindow, clearTargets = false;
  // …and a click's activation target — the nearest element with activation behaviour on its event path (DOM dispatch;
  // the engine's, event_path.rs `activation_target`, none where the path is pruned or the dispatch skipped) — found
  // before any listener runs, which may move the node clicked: its activation behaviour is the one this click has, run
  // once the dispatch is over (below), or its legacy-pre-activation behaviour undone where the click was canceled. (A
  // click that is no MouseEvent activates nothing.)
  const activation = state.type === 'click' && isMouseEvent(event) && nidOf(target) != null;
  let act = null;
  // FAST PATH (no shadow tree on the way): the flattened tree IS the
  // node tree, no retargeting, no slot crossings: target -> root, with
  // `event.target` pinned to the real target.
  // This is the hot path on every app suite (rule 3) — one array, no
  // per-node struct allocation, no slot lookups — and the engine's: the path and the listener stores along it in one
  // call (`eventPathOf`). A shadow root met on the way — a frame's, whose realm's are
  // not this one's to count — or a relatedTarget in a shadow tree takes the flat tree's path after all.
  let shadowed = hasShadowRoots();
  // (…and a trusted animation or transition event, once any object has ever had a listener of a legacy type, its legacy
  // type's listeners where an object has none of its own: `fireLegacyListeners`, the walk's in place of `fireListeners`
  // and `fireOnWindow` then — asked by one read of the engine's flag until a page adds one)
  const legacy = dom.legacyListened[0] === 0 ? undefined : legacyTypeOf(state);
  const fireNode = legacy === undefined ? fireListeners : fireLegacyListeners;
  const fireWindow = legacy === undefined ? fireOnWindow : fireLegacyOnWindow;
  const listened = shadowed || nodesListenTo(state.type) || (legacy !== undefined && nodesListenTo(legacy));
  if (!listened) {
    pathStores = NO_STORES;
    pathStoresGen = nodeStoresGen();
  }
  if (!shadowed) {
    const related = state.relatedTarget;
    const found = eventPathOf(target, formStop, related != null && nodeTypeOf(related) !== undefined ? boundaryNid(related) : null);
    if (found === null) {
      shadowed = true;
    } else if (found !== undefined) {
      path = found[0];
      if (listened) {
        pathStores = found[1];
        pathStoresGen = nodeStoresGen();
      }
      bubbleEnd = found[2];
      toWindow = found[3];
    } else {
      // (…a node the engine holds no slot for — an Attr — is its own path)
      path = [target];
      bubbleEnd = 1;
      toWindow = false;
    }
  }
  if (shadowed) {
    // A shadow tree exists: compute the real DOM event path. The event-parent
    // of a slotted node is its assigned slot (the flattened tree), `target`
    // is retargeted as propagation crosses into lighter trees, and
    // relatedTarget is retargeted per node (and prunes the path when it
    // coincides with the retargeted target).
    const built = buildFlatTreePath(target, event, formStop, activation);
    structs = built.structs;
    bubbleEnd = built.bubbleEnd;
    toWindow = built.toWindow;
    clearTargets = built.clearTargets;
    act = built.activationTarget;
    path = blankList(structs.length);
    for (let i = 0; i < structs.length; i++) path[i] = structs[i].node;
    // structs is empty when the dispatch was suppressed (target is its own
    // retargeted relatedTarget) — nothing fires, so the topSat / windowRel the
    // window phase would use are never read.
    if (structs.length) {
      topSat = structs[structs.length - 1].sat;
      windowRel = built.windowRel;
    } else {
      // (…and it sets no target: DOM dispatch sets one only as it invokes a listener)
      state.target = priorTarget;
    }
    // composedPath() reads these back from within a listener (the window the path goes on to, below, appended).
    state.csimPath = structs;
  }
  // The Window the path goes on to (DOM "get the parent" of a Document): its browsing context's — none for an inert
  // document's, a detached node's, or a `load` (an empty path, a suppressed dispatch, reaches none either).
  const win = state.csimPathWindow = toWindow && state.type !== 'load' ? defaultViewOf(path[path.length - 1]) : null;
  state.csimNodePath = path;   // (…composedPath()'s, as the dispatch took it)
  if (structs && win) state.csimPath = listAppended(state.csimPath, { node: win, flags: 0 });
  // Legacy `window.event` — IE-era global that handlers reach for
  // when no event parameter is in scope. Redmine's inline-autocomplete
  // `values()` callback (`event.target.type === 'text'`) and a few
  // other library entry points rely on it. It is set around each listener's
  // call on that listener's realm's global (events.js `invokeEntries`, which
  // every dispatch's listeners are called through) — not for one whose node is
  // in a shadow tree — so a CROSS-realm listener on a node
  // (`el.addEventListener('x', frames[0].fn)`) reads this event from its own
  // `window.event`, and the dispatching realm's stays what it was meanwhile.
  // Whether that realm needs finding is asked once, for the whole dispatch.
  const perRealm = perRealmCurrentEvent();
  // (…the fast path's asked of the engine apart: no shadow tree prunes or skips it)
  if (activation && !structs) act = dom.activationTarget(boundaryNid(target), null, false, !!state.bubbles, !!state.composed, userPoint(state, 'clientX'), userPoint(state, 'clientY'));
  let pre = null;
  // (…how far up the path its listeners heard it, the capture phase's apart)
  let heard = 0;
  try {
    if (act !== null) pre = legacyPreActivation(act);
    // Capture: window → root → target's parent. Turbo Drive's
    // FormSubmitObserver / LinkClickObserver attach to `window` with
    // `{capture: true}` and call `event.preventDefault()` to take
    // over the navigation / submission; skipping the window hop
    // means every form falls through to the Ruby-side
    // submit_form_spec without Turbo's turbo-stream Accept header,
    // and the receiving controller (e.g. Avo actions) raises
    // `ActionController::UnknownFormat`.
    state.eventPhase = 1;
    // window sits outside every shadow tree -> it sees the topmost
    // shadow-adjusted target and the fully-retargeted relatedTarget. An empty
    // path means the dispatch was suppressed (target is its own retargeted
    // relatedTarget) — nothing, not even window, is invoked, nor a target set.
    if (structs && path.length) {
      state.target = topSat;
      if (windowRel !== undefined) state.relatedTarget = windowRel;
    }
    // (…a TouchEvent's touches retargeted against each object whose listeners run: events.js `retargetTouches` — the
    // target's tree's alike on a path no shadow tree retargets)
    if (path.length) retargetTouches(state, structs ? null : target);
    // Each node's listener store, the whole path's at once — again, where a node has gained one since.
    let stores = pathStores, storesGen = pathStoresGen;
    if (stores === null) {
      stores = listenerStoresOf(path, state.type, legacy);
      storesGen = nodeStoresGen();
    }
    const storeAt = (i) => {
      if (storesGen !== nodeStoresGen()) {
        stores = listenerStoresOf(path, state.type, legacy);
        storesGen = nodeStoresGen();
      }
      // (…past the end of NO_STORES none of Array.prototype's)
      return i < stores.length ? stores[i] : undefined;
    };
    fireWindow(win, event, true, perRealm);
    if (!state.propagationStopped) {
      for (let i = path.length - 1; i > 0; i--) {
        fireNode(path[i], event, true, storeAt(i), perRealm, structs && structs[i]);
        if (state.propagationStopped) break;
      }
    }
    if (path.length && !state.propagationStopped) {
      state.eventPhase = 2;
      // At AT_TARGET the spec visits the target in BOTH the capture and the
      // bubble traversal, so its CAPTURING listeners fire before its
      // non-capturing ones (independent of registration order), and a
      // stopPropagation() in a capturing target listener suppresses the
      // non-capturing ones (the bubble-traversal `invoke` bails on the
      // stop-propagation flag).
      const atTarget = structs && structs[0];
      fireNode(target, event, true, storeAt(0), perRealm, atTarget);
      if (!state.propagationStopped) fireNode(target, event, false, storeAt(0), perRealm, atTarget);
      heard = 1;
    }
    // (…an event that does not bubble going on to the hosts it has left the shadow trees of, each its own shadow-adjusted
    // target: what a page's `host.addEventListener('focus', …)` hears of a field in there)
    if (path.length && !state.propagationStopped && (state.bubbles || structs)) {
      state.eventPhase = 3;
      // `submit` / `reset` events do not bubble past an ancestor <form> (`bubbleEnd`):
      // a nested form's submission never reaches an outer form's listeners
      // (nor anything above it, including window). The CAPTURE phase is
      // unaffected — only the upward bubble is truncated at the first
      // ancestor form. No spec text says so — DOM dispatch bubbles it on —
      // but Chrome 155 and Firefox both stop it there (Blink's
      // HTMLFormElement::HandleLocalEvents, Gecko's GetEventTargetParent), and
      // DOM Event-dispatch-single-activation-behavior counts an outer form's
      // `submit` as a second activation.
      for (let i = 1; i < bubbleEnd; i++) {
        if (!state.bubbles && (structs[i].flags & STEP_AT_TARGET) === 0) continue;
        fireNode(path[i], event, false, storeAt(i), perRealm, structs && structs[i]);
        heard = i + 1;
        if (state.propagationStopped) break;
      }
      if (state.bubbles && !state.propagationStopped && bubbleEnd === path.length) {
        if (structs) {
          state.target = topSat;
          if (windowRel !== undefined) state.relatedTarget = windowRel;
          state.eventPhase = 3;       // per-node overrides may have left it AT_TARGET
          retargetTouches(state, null);
        }
        fireWindow(win, event, false, perRealm);
      }
    }
  } finally {
    // Per spec, the end of dispatch resets the event to its post-dispatch
    // state: eventPhase NONE, currentTarget null, empty path (so
    // composedPath() returns []), and the dispatch / stop-propagation /
    // stop-immediate flags unset (so the event can be re-dispatched and
    // reports cancelBubble=false afterwards). `finally` survives a
    // throwing listener.
    state.eventPhase = 0;
    state.currentTarget = null;
    state.dispatchFlag = false;
    state.csimPathWindow = null;
    state.csimNodePath = null;
    state.propagationStopped = false;
    state.immediatePropagationStopped = false;
    // An InputEvent's target ranges end with its dispatch, as Chrome's do: a captured event read afterwards has none
    // (input-events-get-target-ranges).
    if (state.targetRanges !== undefined) state.targetRanges = pageList();
    // The records its listeners' changes queued delivered at the microtask checkpoint, not as it ends — a synchronous
    // flush here would re-enter Trix's reparse → loadHTML inside its own custom-event dispatch (its observer's
    // stop()/start() bracket relies on delivery after its synchronous code) — by the agent's one mutation observer
    // microtask, queued where none is (DOM "queue a mutation observer microtask"): a second would deliver what a
    // callback changes ahead of what it queued first.
    if (hasObservers()) queueMutationObserverMicrotask();
    // Drop the per-dispatch path state (so composedPath() returns [] — the
    // dispatch flag is also clear) and apply the spec post-dispatch target
    // state. Unlike a flat dispatch, the shadow path does NOT restore the
    // original target: per DOM dispatch the event keeps its last
    // shadow-adjusted target (e.g. the host for a composed event), or null
    // when "clear targets" holds. A suppressed (empty-path) dispatch left
    // target untouched, so leave it alone there.
    if (structs) {
      if (path.length) {
        if (clearTargets) {
          state.target = null;
          state.relatedTarget = null;
          retargetTouches(state, null, true);
        } else {
          // Not cleared: the event keeps its topmost shadow-adjusted target
          // and fully-retargeted relatedTarget (e.g. both retargeted to their
          // respective hosts for a composed cross-tree event).
          state.target = topSat;
          if (windowRel !== undefined) state.relatedTarget = windowRel;
          retargetTouches(state, topSat);
        }
      }
      state.csimPath = null;
    }
  }
  // (…and an SVG animation timed by it begins or ends: smil.rs)
  if (heard > 0 && dom.eventsTiming[0] !== 0) dom.smilHear(state.type, path, heard);
  // The activation behaviour runs AFTER the dispatch cleanup above (DOM: once the event's state has been reset), so a
  // listener of what it fires — a checkbox's `change` — sees the click in its post-dispatch state and may even dispatch
  // it again.
  if (act !== null) {
    if (!state.canceled) {
      // (…a button or an input it did nothing for passing it on to the link that is in, but a click a label passed on to it)
      const link = activationBehavior(act, event, target, pre) || !state.bubbles || state.labeled ? null : dom.activationPast(act, path);
      if (link !== null) activationBehavior(link, event, target, null);
    } else if (pre) {
      legacyCanceledActivation(act, pre);
    }
  }
  return !state.canceled;
}

// A node's listeners of one pass (`capture`) — its `store`, the listener store along the path the walk holds.
function fireListeners(node, event, capture, store, perRealm, s) {
  const state = eventState(event);
  let shadowed = false;
  // Shadow DOM: a listener sees `event.target` retargeted to whatever it
  // is allowed to observe (the shadow-adjusted target) and a likewise
  // retargeted `relatedTarget`. `s`, its struct, is only given when a
  // ShadowRoot exists, so the common non-shadow case skips this branch
  // entirely (target stays as assigned by walkPath).
  if (s) {
    state.target = s.sat;
    if (s.rel !== undefined) state.relatedTarget = s.rel;
    retargetTouches(state, node);
    // A node that is its own shadow-adjusted target (the host of a crossed
    // shadow tree, seen from the lighter tree) is AT_TARGET even though the
    // capture/bubble walk reaches it mid-path — not CAPTURING/BUBBLING.
    state.eventPhase = (s.flags & STEP_AT_TARGET) !== 0 ? 2 : (capture ? 1 : 3);
    // `window.event` hides the event from listeners inside a shadow tree — the one the node was in as the path was
    // built, wherever a listener has moved it since.
    shadowed = (s.flags & STEP_IN_SHADOW) !== 0;
  }
  // HTML event-handler IDL attributes (`el.onclick` / inline `onclick="…"` /
  // `document.onkeydown` / `shadowRoot.onslotchange`) are ordinary registered
  // listeners (see events.js installEventHandlerAttrs / syncInlineEventHandler):
  // the IDL setter and every content-attribute mutation add a wrapper listener to
  // the node's listener store, so they fire below at their true registration position — no
  // separate on-handler pass, and Text / Comment / handler-less nodes pay nothing.
  if (!store || !store[state.type]?.length) return;
  state.currentTarget = node;
  // …each called as the flat dispatch calls it (`invokeEntries`).
  invokeEntries(state, event, store, capture, node, perRealm, shadowed);
}

// ---------------------------------------------------------------------------
// Shadow-DOM event path (DOM "dispatch" algorithm). Only reached when a shadow
// tree exists on the page (see the `hasShadowRoots()` gate in walkPath).
// ---------------------------------------------------------------------------

// Fire `win`'s listeners for a dispatch over its document — through its own realm's window phase where it is another
// realm's window.
function fireOnWindow(win, event, capture, perRealm) {
  if (!win) return;
  if (win === globalThis) fireWindowListeners(event, capture, perRealm);
  else hooksOf(win)?.fireWindowListeners?.(event, capture);
}

// DOM "invoke" steps 8-10, for an event of a legacy type (events.js `legacyTypeOf`): where the object's listener store
// holds none of the event's type and some of the legacy one, those run, with the event's `type` the legacy one while
// they do. Only a walk of such an event takes these, so no other dispatch pays for the question — and they ask the
// event's legacy type again rather than have the walk hand it over, which would make it a variable every walk's closures
// keep.
function fireLegacyListeners(node, event, capture, store, perRealm, s) {
  asLegacyWhereUnheard(eventState(event), store, () => fireListeners(node, event, capture, store, perRealm, s));
}
function fireLegacyOnWindow(win, event, capture, perRealm) {
  asLegacyWhereUnheard(eventState(event), win && listenersOf(win), () => fireOnWindow(win, event, capture, perRealm));
}
function asLegacyWhereUnheard(state, store, fire) {
  const legacy = legacyTypeOf(state);
  if (!store || store[state.type]?.length || !store[legacy]?.length) {
    fire();
    return;
  }
  const original = state.type;
  state.type = legacy;
  try { fire(); } finally { state.type = original; }
}

// DOM "retarget" (https://dom.spec.whatwg.org/#retarget), the engine's (event_path.rs): bubble `a` up out of any shadow
// tree that `b` cannot see, so a listener on `b` observes the nearest host instead of an encapsulated node. Used for both
// the shadow-adjusted target and relatedTarget. `b` may be the Window (not a node): no node's root is its ancestor, so
// `a` retargets all the way out.
export function retarget(a, b) {
  if (!a || nodeTypeOf(a) === undefined) return a;
  const answer = dom.retarget(boundaryNid(a), b && nodeTypeOf(b) !== undefined ? boundaryNid(b) : null);
  return answer[0] || a;
}
setRetargeter(retarget);

// The composed event path from `target` (the testdriver shim's, which asks whose listeners a UA event it fires would
// reach), the engine's: target to top, the Window apart.
hostSteps.composedPathOf = (target) => {
  const walked = dom.eventPath(boundaryNid(target), null, false, true, false, false, false);
  const nodes = walked[0], steps = walked[1];
  return listBuild((add) => {
    for (let k = 0; k < steps.length; k += 4) add(nodes[steps[k]]);
  });
};

// …and whether a listener that is not passive hears an event of `type` at `target` that bubbles, on its composed path or the
// window: what makes a trusted `wheel` or touch event cancelable.
hostSteps.heardCancelably = (target, type) => {
  const path = hostSteps.composedPathOf(target), active = (list) => listSome(list, (l) => !l.passive);
  if (listSome(path, (node) => active(hostSteps.listenersFor(node, type)))) return true;
  return path[path.length - 1] === globalThis.document && active(hostSteps.windowListenersFor(type));
};

// An event's relatedTarget as the engine's event path takes it: a node's nid, else whether there is something else.
function relatedArgs(state) {
  const related = state.relatedTarget;
  if (related == null) return [null, false];
  return nodeTypeOf(related) !== undefined ? [boundaryNid(related), false] : [null, true];
}

// Where a user's click was in the viewport, along `axis` (`clientX`, `clientY`) — undefined for a script's.
function userPoint(state, axis) {
  return state.isTrusted && !state.noPoint ? state[axis] : undefined;
}

// Build the DOM event path, the engine's (event_path.rs `eventPath`): an ordered list of structs, one per visited node
// (target -> top; the Window, fired separately, is appended to composedPath() by the caller). Each
// struct carries `sat` (the shadow-adjusted target listeners on that node see), `rel` (relatedTarget retargeted against
// that node, or undefined when the event has none), and its `flags` — the closed-root / closed-slot ones composedPath()
// trims by, `STEP_IN_SHADOW` and `STEP_AT_TARGET`. Empty where the event is not dispatched at all (its target is its own
// retargeted relatedTarget). Beside them, the rest of the dispatch's plan: where its bubbling ends (`formStop`, a
// `submit` or `reset`), whether it goes on to a Window, DOM "clearTargets", the relatedTarget the Window sees, and, for
// a click (`activation`), its activation target.
// (event_path.rs's: the node's root is a shadow root; the node is its own shadow-adjusted target)
function buildFlatTreePath(origTarget, event, formStop, activation) {
  const state = eventState(event);
  const related = state.relatedTarget != null ? state.relatedTarget : null;
  const relatedPath = relatedArgs(state), touchNodes = touchTargetNodes(state), touchNids = touchNodes && newList();
  if (touchNodes) for (let i = 0; i < touchNodes.length; i++) appendTo(touchNids, boundaryNid(touchNodes[i]));
  const eventPath = dom.eventPath(
    boundaryNid(origTarget),
    relatedPath[0],
    relatedPath[1],
    !!state.composed,
    formStop,
    activation,
    !!state.bubbles,
    touchNids,
    userPoint(state, 'clientX'),
    userPoint(state, 'clientY')
  );
  const nodes = eventPath[0], steps = eventPath[1], plan = eventPath[2];
  const relatedOf = (slot) => (slot === -1 ? undefined : slot === -2 ? related : nodes[slot]);
  const n = typedArrayLength(steps), structs = blankList(n / 4);
  for (let i = 0, k = 0; k < n; i++, k += 4) {
    structs[i] = {
      node: nodes[steps[k]],
      sat: nodes[steps[k + 1]],
      rel: relatedOf(steps[k + 2]),
      flags: steps[k + 3]
    };
  }
  return {
    structs,
    bubbleEnd:        plan[0],
    toWindow:         plan[1] === 1,
    clearTargets:     plan[2] === 1,
    windowRel:        relatedOf(plan[3]),
    activationTarget: plan[4] === -1 ? null : nodes[plan[4]]
  };
}
