// Web Locks (navigator.locks): LockManager and Lock, generated from their IDL. The lock managers are the engine's
// (web_locks.rs) — one per storage bucket, shared by every realm and worker of an origin in the session — and this
// realm an agent of theirs (agents.rs): what a manager grants or steals for another agent's call comes as a notice,
// a task of its own. Here are what a request's caller holds: its callback, the promise `request` returned and the
// promise the callback's answer settles, which releases the lock.

import { addAbortAlgorithm, removeAbortAlgorithm } from './events.js';
import { signalAborted, signalReason } from './abort.js';
import { deliver, joinAgent } from './engine-notices.js';
import { defineLock, defineLockManager } from './generated/bindings.js';
import { clientId } from './sw-client.js';
import { queueTask } from './timers.js';
import {
  IntrinsicPromise,
  PLATFORM,
  callbackRetired,
  promiseResolvedWith,
  promiseThen,
  rejectedPromise
} from './webidl.js';
import { DOMException } from './dom-exception.js';
import { builtList, dom, listPush, newList } from './engine.js';
import { InternalMap, reflectApply } from './intrinsics.js';
import { GRANTED, STOLEN } from './generated/engine/web_locks.js';
import { QUEUED, IF_AVAILABLE, STEAL } from './generated/engine/web_locks.js';

// This realm's requests, by the manager's number for each: `{ name, mode, callback, resolve, reject, signal, aborted,
// called, stolen }` — a granted one's until its lock is released.
const requests = new InternalMap();

const Lock = defineLock({
  init(slots, name, mode) {
    slots.name = name;
    slots.mode = mode;
  }
});

const error = (name, message) => new DOMException(message, name);
// "Obtain a lock manager": none for an opaque origin (a sandboxed frame's, a data: worker's) — a SecurityError — and none
// for a document no longer fully active, whose `request` and `query` are an InvalidStateError before anything else.
function storageKey() {
  if (!dom.documentFullyActive()) throw error('InvalidStateError', 'The document is not fully active.');
  const key = dom.originStorageKey();
  if (key === null) throw error('SecurityError', 'Access to the Locks API is denied in this context.');
  joinAgent(GRANTED, STOLEN, notice);
  return key;
}

// §3.5 "request a lock", from the checks of `request()` (§4.1) on: the manager queues it, or answers that it is not
// available, or steals for it; its callback runs as it is granted.
function request(name, options, callback) {
  return new IntrinsicPromise((resolve, reject) => {
    const key = storageKey();
    const { mode, ifAvailable, steal, signal } = options;
    // (…the options' checks the engine's, in their order: web_locks.rs `locksRefusal`)
    const refused = dom.locksRefusal(name, mode === 'exclusive', steal, ifAvailable, signal !== undefined);
    if (refused) throw error('NotSupportedError', REFUSALS[refused]);
    if (signal !== undefined && signalAborted(signal)) throw signalReason(signal);
    const id = dom.locksRequest(key, name, mode === 'exclusive', steal ? STEAL : ifAvailable ? IF_AVAILABLE : QUEUED, clientId());
    if (id === null) {
      // (…not available: the callback called with null, a task later, and the promise resolved with its answer)
      queueTask(() => reflectApply(promiseThen, answer(callback, null), [resolve, reject]));
      return;
    }
    const r = { name, mode, callback, resolve, reject, signal, aborted: null, called: false, stolen: false };
    requests.set(id, r);
    // §3.8 "abort the request": out of its queue and the promise rejected — and a request granted whose callback is yet
    // to be called (its task queued) is aborted all the same, its lock let go (`signal.https.any.js`: "this abort should
    // be processed synchronously" though the lock was grantable). Once the callback runs, an abort is nothing to it.
    if (signal !== undefined) {
      r.aborted = () => {
        if (requests.get(id) !== r || r.called) return;
        if (!dom.locksAbort(id)) dom.locksRelease(id);
        requests.delete(id);
        reject(signalReason(signal));
        deliver();
      };
      addAbortAlgorithm(signal, r.aborted);
    }
    deliver();
  });
}
// The callback invoked (Web IDL "invoke a callback function"): its answer, as a promise — what it threw a rejection. One
// of a realm whose document is no longer fully active (webidl.js `callbackRetired`) is not called, and the request
// rejected, its lock let go, as in Chrome (an `Error`) and Firefox (a NotSupportedError) — measured 2026-12-22, the lock
// granted at once or after a wait; whatwg/webidl#993 names no error yet: the one a NodeFilter's throws (dom-nodes.js
// `filterNode`).
function answer(callback, lock) {
  if (callbackRetired(callback)) return rejectedPromise(new TypeError('The provided callback is no longer runnable.'));
  let r;
  try {
    r = reflectApply(callback, undefined, [lock]);
  } catch (e) {
    return rejectedPromise(e);
  }
  return promiseResolvedWith(r);
}
function notice(kind, later, id) {
  const r = requests.get(id);
  if (r === undefined) return;
  switch (kind) {
    case GRANTED:
      // §3.6: the callback called with the Lock, a task of its own; as the promise it answered settles the lock is
      // released and the promise `request` returned settles as it did — unless it was stolen meanwhile.
      queueTask(() => {
        if (requests.get(id) !== r) return;
        r.called = true;
        // (…§4.4: the abort algorithm removed from its signal as the callback is invoked)
        if (r.aborted !== null) removeAbortAlgorithm(r.signal, r.aborted);
        const waiting = answer(r.callback, new Lock(PLATFORM, r.name, r.mode));
        const settled = (ok) => (v) => {
          requests.delete(id);
          if (dom.locksRelease(id)) deliver();
          if (!r.stolen) (ok ? r.resolve : r.reject)(v);
        };
        reflectApply(promiseThen, waiting, [settled(true), settled(false)]);
      });
      break;
    case STOLEN:
      // (…its holder's promise rejected at once: an AbortError — the lock is the thief's)
      queueTask(() => {
        r.stolen = true;
        r.reject(error('AbortError', 'The lock request was aborted.'));
      });
      break;
  }
}

const LockManager = defineLockManager({
  request_name_callback: (_, name, callback) => request(name, LOCK_OPTION_DEFAULTS, callback),
  request_name_options_callback: (_, name, options, callback) => request(name, options, callback),
  // §4.2 "query": the manager's held locks and pending requests, a task later.
  query: () => new IntrinsicPromise((resolve) => {
    const key = storageKey();
    const flat = dom.locksQuery(key);
    const info = (at) => ({ name: flat[at], mode: flat[at + 1] ? 'exclusive' : 'shared', clientId: flat[at + 2] });
    const held = newList(), pending = newList();
    for (let at = 1, n = 0; at < flat.length; at += 3, n++) listPush(n < flat[0] ? held : pending, info(at));
    queueTask(() => resolve({ held: builtList(held), pending: builtList(pending) }));
  })
});
// What `locksRefusal` refused, by its code, as the NotSupportedError's message.
const REFUSALS = [
  null,
  "Names starting with '-' are reserved.",
  "The 'steal' and 'ifAvailable' options cannot be used together.",
  "The 'steal' option may only be used with 'exclusive' locks.",
  "The 'signal' option cannot be used with 'steal' or 'ifAvailable'."
];
const LOCK_OPTION_DEFAULTS = Object.freeze({ mode: 'exclusive', ifAvailable: false, steal: false, signal: undefined });

// NavigatorLocks' `locks`: this realm's manager object — a window's Navigator and a worker's WorkerNavigator alike.
let manager = null;
export const lockManager = () => (manager ??= new LockManager(PLATFORM));
