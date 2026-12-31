// DOMException and QuotaExceededError (Web IDL §3.14), apart from the events they are thrown beside: what nearly every
// module throws, so a module low in the graph can import it without closing a cycle through events.js.
import { convertDOMExceptionArguments, convertQuotaExceededErrorArguments, installDOMException, installQuotaExceededError } from './generated/bindings.js';
import {
  callbackRetired, makeSlots, reflectConstruct, registerInterface, rejectedPromise, resolvedPromise, rootInterface, slotsOf
} from './webidl.js';
import { hostSteps } from './engine.js';
import { InternalWeakSet, reflectApply } from './intrinsics.js';

// DOMException (Web IDL §3.14.1), generated from its IDL: an Error whose name, message and legacy code are its internal
// slots (`exceptionOf`) — read through the interface's getters, never own data a page could overwrite — any realm's
// to read: a structured clone of one is one. core-js's DOMException polyfill (Mastodon's `polyfills` chunk) reads
// `globalThis.DOMException.prototype` at module init, so it is there from the snapshot on.
// Its object is an Error's — made by Error for the class being constructed, so it has a stack, Error's own `message`
// there for that stack's head alone (the interface's getter answers it, as the slots hold it) — while the interface
// object's [[Prototype]] is %Function.prototype% and its prototype's Error's (Web IDL §3.14.1), as `extends Error`
// would not have it.
// (…an Error of `newTarget`'s, which is what gives it a stack: a QuotaExceededError's too)
const ErrorOfRealm = Error;
function makeException(newTarget, message, name) {
  const self = reflectConstruct(ErrorOfRealm, [message], newTarget);
  delete self.message;
  const s = makeSlots(self, 'DOMException');
  s.name = name;
  s.message = message;
  s.code = LEGACY_CODES[name] || 0;
  return self;
}
// (…a derived class's constructor, which makes no object of its own, nor reads `new.target.prototype` for one: the one read
// Web IDL has, as the object is made, after its arguments)
export class DOMException extends Error {
  constructor(message, name) {
    const converted = convertDOMExceptionArguments(message, name);
    message = converted[0];
    name = converted[1];
    return makeException(new.target, message, name);
  }
}
// What a page's use of another origin's window or Location throws, but for their CrossOriginProperties.
export const crossOriginSecurityError = () => new DOMException('Blocked a frame from accessing a cross-origin frame.', 'SecurityError');
rootInterface(DOMException);
Object.setPrototypeOf(DOMException.prototype, Error.prototype);
// The legacy codes of the names that have one (Web IDL §3.14.1's table), each its DOMException constant's.
const INDEX_SIZE_ERR = 1, HIERARCHY_REQUEST_ERR = 3, WRONG_DOCUMENT_ERR = 4, INVALID_CHARACTER_ERR = 5;  // IDL: DOMException
const NO_MODIFICATION_ALLOWED_ERR = 7, NOT_FOUND_ERR = 8, NOT_SUPPORTED_ERR = 9, INUSE_ATTRIBUTE_ERR = 10;  // IDL: DOMException
const INVALID_STATE_ERR = 11, SYNTAX_ERR = 12, INVALID_MODIFICATION_ERR = 13, NAMESPACE_ERR = 14;  // IDL: DOMException
const INVALID_ACCESS_ERR = 15, TYPE_MISMATCH_ERR = 17, SECURITY_ERR = 18, NETWORK_ERR = 19, ABORT_ERR = 20;  // IDL: DOMException
const URL_MISMATCH_ERR = 21, QUOTA_EXCEEDED_ERR = 22, TIMEOUT_ERR = 23, INVALID_NODE_TYPE_ERR = 24;  // IDL: DOMException
const DATA_CLONE_ERR = 25;  // IDL: DOMException
const LEGACY_CODES = { __proto__: null,
  IndexSizeError:             INDEX_SIZE_ERR,
  HierarchyRequestError:      HIERARCHY_REQUEST_ERR,
  WrongDocumentError:         WRONG_DOCUMENT_ERR,
  InvalidCharacterError:      INVALID_CHARACTER_ERR,
  NoModificationAllowedError: NO_MODIFICATION_ALLOWED_ERR,
  NotFoundError:              NOT_FOUND_ERR,
  NotSupportedError:          NOT_SUPPORTED_ERR,
  InUseAttributeError:        INUSE_ATTRIBUTE_ERR,
  InvalidStateError:          INVALID_STATE_ERR,
  SyntaxError:                SYNTAX_ERR,
  InvalidModificationError:   INVALID_MODIFICATION_ERR,
  NamespaceError:             NAMESPACE_ERR,
  InvalidAccessError:         INVALID_ACCESS_ERR,
  TypeMismatchError:          TYPE_MISMATCH_ERR,
  SecurityError:              SECURITY_ERR,
  NetworkError:               NETWORK_ERR,
  AbortError:                 ABORT_ERR,
  URLMismatchError:           URL_MISMATCH_ERR,
  QuotaExceededError:         QUOTA_EXCEEDED_ERR,
  TimeoutError:               TIMEOUT_ERR,
  InvalidNodeTypeError:       INVALID_NODE_TYPE_ERR,
  DataCloneError:             DATA_CLONE_ERR
};
// A DOMException's slots — any realm's — or undefined for anything else.
export const exceptionOf = (o) => slotsOf(o, 'DOMException');
registerInterface('DOMException', (o) => exceptionOf(o) !== undefined);
installDOMException(DOMException, {});

// QuotaExceededError (Web IDL §3.14.2): a DOMException named so, with the quota and the amount requested where its
// options give them — neither negative, nor the amount less than the quota.
export class QuotaExceededError extends DOMException {
  constructor(message, options) {
    const converted = convertQuotaExceededErrorArguments(message, options);
    message = converted[0];
    options = converted[1];
    const { quota = null, requested = null } = options;
    if (quota !== null && quota < 0) throw new RangeError("Failed to construct 'QuotaExceededError': The quota must not be negative.");
    if (requested !== null && requested < 0) throw new RangeError("Failed to construct 'QuotaExceededError': The requested amount must not be negative.");
    if (quota !== null && requested !== null && requested < quota) {
      throw new RangeError("Failed to construct 'QuotaExceededError': The requested amount must not be less than the quota.");
    }
    const self = makeException(new.target, message, 'QuotaExceededError');
    const slots = makeSlots(self, 'QuotaExceededError');
    slots.quota = quota;
    slots.requested = requested;
    return self;
  }
}
const quotaErrorOf = (o) => slotsOf(o, 'QuotaExceededError');
registerInterface('QuotaExceededError', (o) => quotaErrorOf(o) !== undefined);
installQuotaExceededError(QuotaExceededError, {});

// A DOMException the engine throws (clone.rs `throw_dom_exception`): made by this realm's own constructor, whatever a page
// has put at `globalThis.DOMException`.
hostSteps.newDOMException = (message, name) => (
  name === 'QuotaExceededError' ? new QuotaExceededError(message) : new DOMException(message, name)
);

// The DataCloneErrors a structured clone throws of its own — the bindings' and the engine's (clone.rs
// `throw_data_clone_error`) — told apart from one a page's getter threw as the value was read, which goes on as it was
// thrown (HTML's StructuredSerializeInternal "?"; Chrome, and Firefox but for `pushState`): one of its own is put in the
// words of the operation that refused (structured-clone.js `inWordsOf`, platform-globals.js `postMessageRealm`).
const refusals = new InternalWeakSet();
export function dataCloneError(message) {
  const e = new DOMException(message, 'DataCloneError');
  refusals.add(e);
  return e;
}
hostSteps.dataCloneError = dataCloneError;
// The error a callback of a document no longer fully active (webidl.js `callbackRetired`) is refused with where the
// caller throws or rejects rather than skipping it — a NodeFilter's, a lock's, a stream's underlying source's: a
// NotSupportedError, as Firefox throws and Ladybird has settled on, where Chrome throws a plain `Error` (measured
// 2026-12-22); Web IDL names none yet (whatwg/webidl#993), and this one error is what each refusal makes. `prefix` the
// operation's, in Chrome's words ("Failed to execute 'x' on 'Y': ").
export const retiredCallbackError = (prefix = '') =>
  new DOMException(`${prefix}The provided callback is no longer runnable.`, 'NotSupportedError');
// …and a callback that answers a promise invoked with `args` (Web IDL "invoke a callback function"): its answer, as a
// promise — what it threw a rejection, and one that is refused that error's.
export function promiseAnswered(callback, args) {
  if (callbackRetired(callback)) return rejectedPromise(retiredCallbackError());
  try {
    return resolvedPromise(reflectApply(callback, undefined, args));
  } catch (e) {
    return rejectedPromise(e);
  }
}
// …`e`, one of them, in the words of `prefix` and of `D`'s realm (a target window's); any other as it is
export function refusalInWordsOf(e, prefix, D = DOMException) {
  if (!refusals.has(e)) return e;
  const words = new D(prefix + exceptionOf(e).message, 'DataCloneError');
  refusals.add(words);
  return words;
}

// A DOMException's serialization (its [Serializable] steps): its name and message — and a QuotaExceededError's quota
// and amount requested — as plain data, which `deserializeException` makes one of this realm again. Shared by the
// structured clone and a worker's messages.
export function serializeException(e) {
  const s = exceptionOf(e), q = quotaErrorOf(e);
  return q ? { name: s.name, message: s.message, quota: q.quota, requested: q.requested } : { name: s.name, message: s.message };
}
export function deserializeException(data) {
  if (data.name === 'QuotaExceededError' && 'quota' in data) {
    return new QuotaExceededError(data.message, { quota: data.quota ?? undefined, requested: data.requested ?? undefined });
  }
  return new DOMException(data.message, data.name);
}
