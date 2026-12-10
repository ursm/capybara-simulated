// requestIdleCallback (Cooperative Scheduling of Background Tasks §5): the window's idle request callbacks are the
// engine's (timers.rs `idle*`) — requested, cancelled, made runnable as an idle period begins and taken as it runs them,
// which the event loop does as a step has nothing due (timers.js `runIdlePeriod`) — and IdleDeadline, generated from its
// IDL, the deadline a callback is handed.

import { defineIdleDeadline } from './generated/bindings.js';
import { idleCancel, idleRequest, setIdleInvoke } from './timers.js';
import { PLATFORM, slotsOf, exposeInterface } from './webidl.js';
import { dom, realmHooks } from './engine.js';
import { reflectApply } from './intrinsics.js';

const IdleDeadline = defineIdleDeadline({
  // (…its realm's engine with it: `timeRemaining` reads the idle period and the clock of the realm it was made in,
  // whichever realm's method is called on it — a frame's `IdleDeadline.prototype.timeRemaining` on the window's deadline;
  // the event loop's period as it stands, a later one's for a deadline kept past its own — HTML "computeDeadline")
  init(slots, didTimeout) {
    slots.didTimeout = didTimeout;
    slots.dom = dom;
  },
  // §5.1: what is left of the idle period — none for a callback its timeout ran, nor once the deadline passed.
  timeRemaining(deadline) {
    const s = slotsOf(deadline, 'IdleDeadline');
    if (s.didTimeout) return 0;
    return s.dom.idleRemaining();
  }
});
exposeInterface('IdleDeadline', IdleDeadline);

// §5.2: the callback appended to the window's list, and with a timeout a task queued to run it that long after, its
// deadline timed out, if no idle period has by then.
export const requestIdleCallback = (callback, options) => idleRequest(callback, options.timeout ?? 0, timedOut);
export const cancelIdleCallback = idleCancel;
// §5.6 "invoke idle callback timeout algorithm".
function timedOut(handle) {
  const callback = dom.idleTake(handle, false);
  if (callback !== undefined) invoke(callback, true);
}
// The callback invoked with its deadline, what it throws reported (Web IDL "invoke a callback function").
function invoke(callback, didTimeout) {
  try {
    reflectApply(callback, undefined, [new IdleDeadline(PLATFORM, didTimeout)]);
  } catch (e) {
    realmHooks.reportCallbackError(callback, e);
  }
}
setIdleInvoke(invoke);
