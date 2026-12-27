// The realm's own Promise at work for the platform: promises it makes and reactions to them, none of which a page is to
// see. `then` and `Promise.resolve` look up the species of the promise they are handed — its `constructor`, which a page may
// have redefined on `Promise.prototype` (core-js puts its own there) or given a getter, and that one's `Symbol.species` —
// where Web IDL's "react" reads neither, nor do Chrome 159 and Firefox 162 (measured 2026-12-27). So the two are ours again
// for as long as the engine reads them, a page that changed neither paying for the look alone. No script runs meanwhile, but
// for the `then` getter of an object a promise is resolved with.
// What a page's own promise has of its own — a subclass's constructor, a `constructor` property — is read, as Firefox reads
// it; a page that has frozen its change is read too.
// (The bindings' bundle and the vendored one's, vendor/src/platform.js, both: no import of the platform's here.)
const RealmPromise = Promise, promisePrototype = Promise.prototype, SPECIES = Symbol.species;
const { then } = promisePrototype, { resolve } = Promise;
const reflectApply = Reflect.apply, defineProperty = Reflect.defineProperty, deleteProperty = Reflect.deleteProperty;
const ownDescriptor = Object.getOwnPropertyDescriptor, hasOwn = Object.hasOwn, setPrototypeOf = Object.setPrototypeOf;
const OWN_CONSTRUCTOR = Object.freeze(setPrototypeOf(ownDescriptor(promisePrototype, 'constructor'), null));
const OWN_SPECIES = Object.freeze(setPrototypeOf(ownDescriptor(Promise, SPECIES), null));

// The page's `constructor` and species put aside for the realm's own, to put back (`putBack`) — null where they are its own.
function putAside() {
  const constructor = ownDescriptor(promisePrototype, 'constructor'), species = ownDescriptor(RealmPromise, SPECIES);
  if (constructor !== undefined && hasOwn(constructor, 'value') && constructor.value === RealmPromise
      && species !== undefined && hasOwn(species, 'get') && species.get === OWN_SPECIES.get) return null;
  defineProperty(promisePrototype, 'constructor', OWN_CONSTRUCTOR);
  defineProperty(RealmPromise, SPECIES, OWN_SPECIES);
  return { __proto__: null, constructor, species };
}
function putBack(page) {
  restore(promisePrototype, 'constructor', page.constructor);
  restore(RealmPromise, SPECIES, page.species);
}
function restore(object, key, descriptor) {
  // (…a descriptor's fields its own alone: a page's `Object.prototype.get` is none of them)
  if (descriptor === undefined) deleteProperty(object, key);
  else defineProperty(object, key, setPrototypeOf(descriptor, null));
}

// `then` of `promise`, one of the realm's, as it began — never the one a page put on Promise.prototype.
export function promiseThen(promise, onFulfilled, onRejected) {
  const page = putAside();
  try {
    return reflectApply(then, promise, [onFulfilled, onRejected]);
  } finally {
    if (page !== null) putBack(page);
  }
}
// `v` as a promise (PromiseResolve): one of the realm's the promise it is, else a new one resolved with it.
export function resolvedPromise(v) {
  if (v === null || (typeof v !== 'object' && typeof v !== 'function')) return reflectApply(resolve, RealmPromise, [v]);
  const page = putAside();
  try {
    return reflectApply(resolve, RealmPromise, [v]);
  } finally {
    if (page !== null) putBack(page);
  }
}
