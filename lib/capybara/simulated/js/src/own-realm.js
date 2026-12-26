// The members of an object run as its own realm's, whichever realm's prototype a script took them from.
import { DOMException, exceptionOf } from './dom-exception.js';
import { listIndexOf, listMap } from './engine.js';
import { InternalSet, objectEntries, objectGetPrototypeOf, reflectApply } from './intrinsics.js';

// A member of any realm's binding run on an object another realm made — an iframe's handed to this realm's prototype's
// method — as that realm's own member would: what the object names (a handle into the engine's store, a database) and
// what the member makes and queues (objects, tasks) are its own realm's, and what it throws the caller's (`ownError`).
// Each object carries in its slots whose it is (`realm`): the calling module's record of its implementations, by
// interface, which `realm` is here. The binding's own plumbing (`installEventHandlers`, a shell's `init` and `construct`,
// handed slots, and its `record`) is no member. `runsPageCode`: its steps do — a clone of a page's object reads its getters —
// so what they throw may be the page's, and is left as it is.
const OWN_STEPS = new InternalSet(['installEventHandlers', 'init', 'construct', 'record']);
export function ownRealm(realm, name, slotsOfSelf, impl, runsPageCode = false) {
  realm[name] = impl;
  realm.errors = ERROR_PROTOTYPES;
  const dispatched = {};
  for (let i = 0, list = objectEntries(impl); i < list.length; i++) {
    const member = list[i][0], step = list[i][1];
    // (…its arguments passed on as they came, no spread: a page's array iterator is no step of a member's)
    dispatched[member] = OWN_STEPS.has(member) ? step : function (self) {
      const own = slotsOfSelf(self).realm;
      if (own === realm || runsPageCode) return reflectApply(own[name][member], undefined, arguments);
      try {
        return reflectApply(own[name][member], undefined, arguments);
      } catch (e) {
        throw ownError(e, own.errors);
      }
    };
  }
  return dispatched;
}
// The interfaces and constructors an engine's step throws of: each one's prototype in this realm, by which another tells what
// a step of this one threw, and one of its own made of that.
const THROWN = [
  [Error, (e) => new Error(e.message)],
  [EvalError, (e) => new EvalError(e.message)],
  [RangeError, (e) => new RangeError(e.message)],
  [ReferenceError, (e) => new ReferenceError(e.message)],
  [SyntaxError, (e) => new SyntaxError(e.message)],
  [TypeError, (e) => new TypeError(e.message)],
  [URIError, (e) => new URIError(e.message)],
  [DOMException, (e) => new DOMException(exceptionOf(e).message, exceptionOf(e).name)]
];
export const ERROR_PROTOTYPES = listMap(THROWN, (made) => made[0].prototype);
// An exception a step of the realm of `prototypes` threw, as this realm's: an IDL member's exceptions are its caller's
// realm's (Chrome, Firefox), where the objects it makes are those of the object it is called on.
export function ownError(e, prototypes) {
  const kind = e === null || typeof e !== 'object' ? -1 : listIndexOf(prototypes, objectGetPrototypeOf(e));
  return kind === -1 ? e : THROWN[kind][1](e);
}
