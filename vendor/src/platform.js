import { promiseThen, resolvedPromise } from '../../lib/capybara/simulated/js/src/promise-reactions.js';
import { internalList } from './internal-list.js';

// What web-streams-polyfill's objects are made of, as a platform object of the bindings' is (build_vendor.mjs puts these
// in place of the polyfill's own).
//
// An interface's brand — what its brand checks ask, in place of the polyfill's `instanceof` its own realm's class: a
// private field stamped on each object its class makes, `new` or `Object.create`d (a constructor that returns the object
// it is handed lets a class's private field go on any object), holding the interface's name. Every realm of the isolate
// is made from the one snapshot, which shares the class's private name between them, as webidl.js's `Slots` are shared:
// a method of one realm's prototype takes a stream another realm made, as an internal slot would be read — whatever its
// prototype has since been set to — and an object of a page's, which no class of the polyfill's stamped, is none.
class Stamp { constructor(o) { return o; } }
class Brand extends Stamp {
  #name;
  constructor(o, name) {
    super(o);
    this.#name = name;
  }
  static of(o) { return #name in o ? o.#name : undefined; }
}
export function brand(o, name) {
  new Brand(o, name);
  return o;
}
// (…the interface an object is of, undefined for one no class of the polyfill's made — asked only of an object)
export const brandOf = (o) => Brand.of(o);
export const hasBrand = (o, name) => Brand.of(o) === name;

// The intrinsics the polyfill reads of a global at call time, taken as this bundle loads, before any page has run: a
// page's `Object.prototype.hasOwnProperty`, `Object.create`, `Function.prototype.apply` or `call`, `ArrayBuffer.isView`,
// `Math.min` or `Promise.all` is none of the polyfill's.
// (…its arguments a list, as `Function.prototype.apply` takes none for an absent one)
const reflectApply = Reflect.apply, NO_ARGUMENTS = Object.freeze([]);
export const hasOwn = Object.hasOwn;
export const objectCreate = Object.create;
export const apply = (f, self, args) => reflectApply(f, self, args == null ? NO_ARGUMENTS : args);
export const call = (f, self, ...args) => reflectApply(f, self, args);
export const isView = ArrayBuffer.isView;
export const mathMin = Math.min;
// (…and `Promise.resolve` and `then`, taken as it loads, which look up no species a page put in place)
export { resolvedPromise };
export function then(onFulfilled, onRejected) { return promiseThen(this, onFulfilled, onRejected); }
// (…`Promise.all` over the promises of the polyfill's own — a pipe's shutdown actions — reading no `Promise.resolve` and
// calling no `then` a page put in place: each awaited by the realm's own `then`, its value written into a list of the
// bundle's)
export function promiseAll(promises) {
  return new Promise((resolve, reject) => {
    const values = internalList();
    let left = promises.length;
    if (left === 0) resolve(values);
    for (let i = 0; i < promises.length; i++) {
      promiseThen(promises[i], (value) => {
        values[i] = value;
        if (--left === 0) resolve(values);
      }, reject);
    }
  });
}
