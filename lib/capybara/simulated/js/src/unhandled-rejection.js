// Surface otherwise-silent Promise rejections. A rejection no handler ever sees — a fire-and-forget async function
// (`el.onclick = async () => { await save(); }` where save throws), a `Promise.resolve().then(() => undef.foo)` chain
// in an app's lazy module init, a bare `Promise.reject(...)` — would disappear without trace: the V8 embedding has no
// DevTools to route it to. V8's SetPromiseRejectCallback reports each one; rusty_racer forwards it via
// `RustyRacer.setPromiseRejectHandler` as raw (event, contextId, promise, reason) at reject time, leaving HTML's
// checkpoint-timing bookkeeping to us: collect no-handler rejections (event 0), drop ones that gain a handler before
// the flush (event 1), and flush survivors from a task — HTML's "notify about rejected promises", which the microtask
// checkpoint queues as a task that skips each promise handled by the time it runs. The task is queued from a microtask
// the rejection queues (the intrinsic `then`'s, which a page's own `Promise.prototype.then` is not), so it comes after
// every task the rejecting task's own code queued, as the checkpoint's would. So a rejection handled anywhere in the
// microtasks that follow it is no unhandled rejection — a chain handled further down (`p.then(f).catch(h)`), one an
// `await` chain reaches later (testharness's `promise_rejects_js` awaited after another) — and neither is one handled
// in a task that task queued after it (a `setTimeout(0)`'s, a `postMessage`'s: Chrome fires nothing for either).
// Registration is the host's to ask, post-snapshot (`watchPromiseRejections`: `V8Runtime.attach_host_fns`, every
// isolate's: the page's and each worker's) because the host namespace doesn't exist while the snapshot is built. The
// recorder is isolate-wide and lives in the MAIN realm; `realmHooks.logUnhandledRejection` (defined per realm — every realm replays this module from the
// snapshot) lets it route each event to the rejecting promise's own realm via `RustyRacer.contextGlobal`.
//
// Each survivor fires `unhandledrejection` on its realm's global (a `PromiseRejectionEvent`, cancelable; also exposed
// as a global so `event instanceof PromiseRejectionEvent` works for app code), and is logged unless a listener
// `preventDefault()`s it. One that gains a handler after that fires `rejectionhandled` there, from a task (HTML's
// "outstanding rejected promises").

import { PromiseRejectionEvent } from './events.js';
import { fireEvent } from './dispatch.js';
import { queueTask } from './timers.js';
import { platformMicrotask } from './webidl.js';
import { logUncaught } from './console.js';
import { thrownDetail } from './platform-globals.js';
import { dom, entriesOf, hooksOf, hostNamespace, hostSteps, realmHooks } from './engine.js';
import { InternalMap, InternalWeakMap, stringSlice } from './intrinsics.js';

// Fire `unhandledrejection` on `globalThis` per WHATWG HTML spec — its listeners, `onunhandledrejection` among them.
// The event is cancelable; if a listener `preventDefault()`s it, we suppress the console error per spec.
function fireUnhandledRejection(promise, reason) {
  return !fireEvent(globalThis, new PromiseRejectionEvent('unhandledrejection', { __proto__: null, promise, reason, cancelable: true }));
}

const REJECTION_DETAIL = 1200;   // (…how much of a reason's text and stack the line shows)
function logUnhandled(err, promise) {
  if (fireUnhandledRejection(promise || null, err)) return;
  try {
    // (…as Chrome's and Firefox's consoles have it: `Uncaught (in promise) Error: x`, and its stack)
    logUncaught(err, 'Uncaught (in promise)', stringSlice(thrownDetail(err), 'Uncaught '.length, REJECTION_DETAIL));
  } catch (_) {}
}

realmHooks.logUnhandledRejection = function (reason, promise) {
  try { logUnhandled(reason, promise); } catch (_) {}
};
realmHooks.fireRejectionHandled = function (reason, promise) {
  queueTask(() => {
    try { fireEvent(globalThis, new PromiseRejectionEvent('rejectionhandled', { __proto__: null, promise, reason })); } catch (_) {}
  }, 0);
};

const pendingRejections   = new InternalMap();
const reportedRejections  = new InternalWeakMap();   // promise → its record, once `unhandledrejection` reported it
let   rejectionFlushQueued = false;
const queueFlush = () => queueTask(flushRejections);

// The global of the realm a rejection's promise belongs to — this one's where it names none — and null where that realm
// is gone (a removed frame's): its rejections are reported nowhere, as a browser's are.
function realmOf(rec) {
  if (rec.contextId == null) return globalThis;
  try { return hostNamespace.contextGlobal(rec.contextId) || null; } catch (_) { return null; }
}

function flushRejections() {
  rejectionFlushQueued = false;
  const entries = entriesOf(pendingRejections);
  pendingRejections.clear();
  for (let i = 0; i < entries.length; i++) {
    const promise = entries[i][0], rec = entries[i][1];
    const g = realmOf(rec);
    const log = g && hooksOf(g)?.logUnhandledRejection;
    if (typeof log !== 'function') continue;
    try { log(rec.reason, promise); } catch (_) {}
    reportedRejections.set(promise, rec);
  }
}

function promiseRejected(event, contextId, promise, reason) {
  if (event === 0) {            // rejected, no handler
    // (…none by a classic script whose errors are muted: HTML HostPromiseRejectionTracker — the script that rejected
    // it the running one, as V8 calls this from inside it)
    if (dom.runningScriptMuted()) return;
    pendingRejections.set(promise, { contextId, reason });
    if (!rejectionFlushQueued) {
      rejectionFlushQueued = true;
      platformMicrotask(queueFlush);
    }
  } else if (event === 1) {     // handler added after reject
    if (!pendingRejections.delete(promise)) {
      const rec = reportedRejections.get(promise);
      if (rec) {
        reportedRejections.delete(promise);
        const g = realmOf(rec);
        try { if (g) hooksOf(g).fireRejectionHandled(rec.reason, promise); } catch (_) {}
      }
    }
  }
  // events 2/3 (reject/resolve after resolved) carry no unhandled state.
}
// (…registered by the host, post-snapshot: `V8Runtime.attach_host_fns`)
hostSteps.watchPromiseRejections = () => hostNamespace.setPromiseRejectHandler(promiseRejected);
