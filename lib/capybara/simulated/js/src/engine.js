import {
  arrayIsArray, mathMax, mathMin, mathTrunc, named, objectDefineProperty, objectGetOwnPropertyDescriptor, objectHasOwn,
  reflectApply, typedArrayConstructorOf, typedArrayKind, typedArrayLength, typedArrayOf
} from './intrinsics.js';
// The engine's ops for this realm — the arena, the style engine, the layout walk, every native step the bindings stand
// on (dom.rs `install`, each op carrying the realm it was installed for) — as this realm's bindings reach them: a
// module binding, no property of the global a page could read, call or replace. The engine hands them over as the
// realm is made, before any script of a page's runs (`__csimTakeEngine`, which the realm's global loses as it is
// called), and keeps them with the realm's global besides, under a private key, for another realm's code that holds
// this realm's window (`engineOf`). None while the bundle is evaluated for the snapshot: what runs at load reads none.
export let dom;
// …the realm's HOST OBJECT (rusty_racer `host_object`), handed over with them: an object no global holds, which the
// host and these bindings share — rusty_racer's namespace on it (`RustyRacer`: the realms of the isolate by number,
// the microtask drain, the transfer of a value between isolates), the host's procs it attaches (`@…`), and the steps
// the host calls (`steps`, below) — so a page reads, calls and replaces none of them. None while the bundle is
// evaluated for the snapshot either.
export let hostObject;
// …and rusty_racer's namespace, off it
export let hostNamespace;

// The steps the host calls a realm by name — every request of the host's into a realm (v8_runtime.rb
// `V8Runtime.engine_call`, which `V8Runtime#call`, `#realm_call` and browser.rb `dom_call` go through): the engine ops it
// calls (HOST_OPS), and the bindings' own, each module's registered as it loads (`hostSteps.query = …`). The host
// reaches them on the realm's host object, `@steps.<step>`, which no script of a page's can name; it resolves each
// step's path once a realm, as it first calls it — a step registered late, a worker's scope's, as well — and calls the
// function it found from then on (v8_runtime.rb `V8Runtime.step_of`). Another realm's bindings reach a realm's steps
// through its hooks (`stepsOf(win)`).
const HOST_OPS = [
  'browsingContextGroup',
  'collectDiscarded',
  'collectGarbage',
  'discardRealm',
  'discardedRealmList',
  'documentInit',
  'dropRealm',
  'forgetOrigins',
  'forgetRealmObjects',
  'locationPart',
  'navigatesInPlace',
  'navigationSource',
  'realmIdentify',
  'setAgentClusterKey',
  'setBlobWindow',
  'setOriginKey',
  'setSteppedWindow',
  'systemFocusAway',
  'systemFocusHere',
  'swGlobalInit',
  'planAfterHiding',
  'plannedNext',
  'plannedThrough',
  'viewportSet',
  'windowKeyOf',
  'windowHasOpener',
  'windowRealmOf',
  'workerPolicies'
];
export const hostSteps = { __proto__: null };
// `o` of no prototype — what V8 reads a property descriptor or a Proxy trap off: a descriptor handed to
// `defineProperty`, what a `getOwnPropertyDescriptor` trap answers, what a `defineProperty` trap is handed — so that
// nothing a page put on Object.prototype (`get`, `set`, `value`, a trap's name) is read off it. (A literal one is made
// `{ __proto__: null, … }`.)
const nullPrototypeOf = Object.setPrototypeOf;
export const protoless = (o) => (o === null || typeof o !== 'object' ? o : nullPrototypeOf(o, null));
// The steps as the host reaches them (`@steps.<step>`): each a function bound to no receiver, so that the object the
// host read it off — which rusty_racer hands a function it calls as its `this` — reaches no step's code, nor anything
// that code hands its `this` to (a page's `Function.prototype.apply` among them). A view over `hostSteps`, made as each
// is first read and again for a step registered anew: a step a worker's scope adds later is there as it is. (The
// bindings' own calls of a step are `hostSteps`'s, unbound.)
const functionBind = Function.prototype.bind;
const boundSteps = { __proto__: null };
function boundStep(name) {
  const step = typeof name === 'string' ? hostSteps[name] : undefined;
  if (typeof step !== 'function') return undefined;
  const held = boundSteps[name];
  if (held !== undefined && held[0] === step) return held[1];
  const bound = reflectApply(functionBind, step, [undefined]);
  boundSteps[name] = [step, bound];
  return bound;
}
const refuse = () => false;
const stepsView = new Proxy({ __proto__: null }, {
  __proto__: null,
  get: (_, name) => boundStep(name),
  getOwnPropertyDescriptor: (_, name) => {
    const value = boundStep(name);
    return value === undefined ? undefined : { __proto__: null, value, writable: false, enumerable: false, configurable: true };
  },
  has: (_, name) => boundStep(name) !== undefined,
  ownKeys: () => NO_ARGUMENTS,
  defineProperty: refuse,
  deleteProperty: refuse,
  set: refuse,
  setPrototypeOf: refuse,
  preventExtensions: refuse
});
// A module's `import.meta` past its `url` (rusty_racer's import-meta handler, HTML HostGetImportMetaProperties): its
// `resolve`, the module script's own — a specifier resolved against its base URL `url` by its realm's import map, marked
// resolved as any resolution is (module_map.rs `moduleResolve`), a TypeError for one that resolves to none.
const MetaTypeError = TypeError;
function importMetaFor(meta, url) {
  const { resolve } = {
    resolve(specifier) {
      specifier = `${specifier}`;
      const resolved = dom.moduleResolve(specifier, url);
      if (resolved === null) {
        throw new MetaTypeError(`Failed to resolve module specifier "${specifier}". Relative references must start with either "/", "./", or "../".`);
      }
      return resolved;
    }
  };
  objectDefineProperty(meta, 'resolve', { __proto__: null, value: resolve, writable: true, enumerable: true, configurable: true });
}
globalThis.__csimTakeEngine = (ops, handed, exposed) => {
  delete globalThis.__csimTakeEngine;
  dom = ops;
  hostObject = realmHooks.hostObject = handed;
  hostNamespace = hostObject.RustyRacer;
  hostNamespace.setImportMetaHandler(importMetaFor);
  realmHooks.parent = realmHooks.top = globalThis;
  stampRealmHooks();
  for (let i = 0; i < HOST_OPS.length; i++) hostSteps[HOST_OPS[i]] = ops[HOST_OPS[i]];
  objectDefineProperty(hostObject, 'steps', { __proto__: null, value: stepsView, writable: false, enumerable: false, configurable: false });
  // (…a spec's realm, which reads the engine's own state off its page: the namespace, its steps by name (`steps`), the
  // host's procs (`host`) and the realm's hooks (`hooks`) — `Native.engine_global`, spec/support/engine_global.rb)
  if (exposed) {
    const exposedNamespace = { __proto__: null, ...hostNamespace, steps: hostSteps, host: hostObject, hooks: realmHooks };
    objectDefineProperty(globalThis, 'RustyRacer', { __proto__: null, value: exposedNamespace, writable: false, enumerable: false, configurable: true });
    objectDefineProperty(globalThis, '__dom', { __proto__: null, value: ops, writable: true, enumerable: false, configurable: true });
  }
};

// A list of the bindings' is walked by index — never by a for…of, a spread or a destructuring, which walk it by
// `Array.prototype[Symbol.iterator]` and `%ArrayIteratorPrototype%.next`, a page's to replace, and which would see — and
// could change — every element (script/check_bridge_statics.mjs holds the bindings to it). `listOf(list)` is one
// handed on as an iterable — to a conversion that iterates it (a `sequence<…>` member of a dictionary the bindings
// fill) — an iterator of its own that steps it by index; `membersOf` / `entriesOf` / `keysOf` / `valuesOf` a Set's or a
// Map's, by the `forEach` the snapshot had, into a list of their own (a Map's entries each `[key, value]`); `charsOf` a
// string's code points.
const setForEach = Set.prototype.forEach, mapForEach = Map.prototype.forEach, codePointAt = String.prototype.codePointAt;
const fromCodePoint = String.fromCodePoint;
export function listOf(list, from = 0) {
  let i = from;
  const it = {
    __proto__: null,
    next: () => (i < list.length ? { value: list[i++], done: false } : { value: undefined, done: true })
  };
  it[Symbol.iterator] = () => it;
  return it;
}
// …and a string's code points, each a string, as a for…of over it gives them (by `String.prototype[Symbol.iterator]`,
// a page's to replace)
export function charsOf(str) {
  const out = newList();
  for (let i = 0; i < str.length;) {
    const c = reflectApply(codePointAt, str, [i]);
    out[out.length] = fromCodePoint(c);
    i += c > 0xffff ? 2 : 1;
  }
  return out;
}
// (…grown with no prototype, so no index setter a page defined on `Array.prototype` meets an element written)
const setPrototypeOf = Object.setPrototypeOf, getPrototypeOf = Object.getPrototypeOf;
export function membersOf(set) {
  const out = newList();
  reflectApply(setForEach, set, [(v) => { out[out.length] = v; }]);
  return out;
}
export function entriesOf(map) {
  const out = newList();
  reflectApply(mapForEach, map, [(v, k) => { out[out.length] = setPrototypeOf([k, v], null); }]);
  return out;
}
// (…a Map's keys, and its values, likewise)
export function keysOf(map) {
  const out = newList();
  reflectApply(mapForEach, map, [(_v, k) => { out[out.length] = k; }]);
  return out;
}
export function valuesOf(map) {
  const out = newList();
  reflectApply(mapForEach, map, [(v) => { out[out.length] = v; }]);
  return out;
}
// Whether `v` is a Set, a Map — the native kinds, a bindings' collection among them — by the brand their `size` getter
// checks (taken as the bundle loaded).
const setSize = Object.getOwnPropertyDescriptor(Set.prototype, 'size').get;
const mapSize = Object.getOwnPropertyDescriptor(Map.prototype, 'size').get;
const branded = (getter, v) => {
  if (v === null || typeof v !== 'object') return false;
  try {
    reflectApply(getter, v, NO_ARGUMENTS);
    return true;
  } catch {
    return false;
  }
};
export const isSet = (v) => branded(setSize, v);
export const isMap = (v) => branded(mapSize, v);
// A list a step builds — the host's answer, or one the bindings keep — by index, with no prototype as it grows: no method
// of `Array.prototype` (`map`, `push`, a page's to replace) builds it, and no index setter a page defined there meets an
// element written; an Array's again once filled, as every other list of the bindings'. `fill(add)` adds each element.
const arrayPrototype = Array.prototype;
// (…one the bindings grow themselves, of no prototype for good: its own `length` and indices alone — `length` empty
// slots where given)
const ArrayConstructor = Array, freezeOwn = Object.freeze;
export const newList = (length) => setPrototypeOf(length === undefined ? [] : new ArrayConstructor(length), null);
// …an Array for a page — the one kind of list a member hands it as its own, made where the intent is to hand it over (an
// empty sequence's value, a default): never grown by the bindings, which build one by `newList` and hand it on by
// `builtList`.
export const pageList = () => [];
// …and the empty list a step reads and never writes — no arguments (`reflectApply(f, x, NO_ARGUMENTS)`): frozen.
export const NO_ARGUMENTS = freezeOwn([]);
// …and a list's first element, undefined for none: no index past its end read — through `Array.prototype`, a page's to
// define a getter on, for an engine's answer.
export const listFirst = (list) => (list.length > 0 ? list[0] : undefined);
// …and one it built so, an Array's again as it is handed on — returned, or resolved with — read, not grown, from then
// on.
export const builtList = (list) => setPrototypeOf(list, arrayPrototype);
export function listBuild(fill) {
  const out = newList();
  fill((v) => { out[out.length] = v; });
  return setPrototypeOf(out, arrayPrototype);
}
// …`value` added at the end of `list`, as `push` adds it but by no `push` of a page's: one the bindings keep, or one
// they hand on, as long as they hold it.
export function listPush(list, value) {
  if (!arrayIsArray(list)) {
    reflectApply(list.push, list, [value]);
    return;
  }
  // (…an Array's — one a page handed over, or one built for it — defined, not set: an index setter a page defined on
  // `Array.prototype` is met by no element of the bindings')
  if (getPrototypeOf(list) === null) list[list.length] = value;
  else objectDefineProperty(list, list.length, { __proto__: null, value, writable: true, enumerable: true, configurable: true });
}
// (…and each element of the array `values`, in order, as `push(...values)` adds them)
export function listAppend(list, values) {
  const n = values.length;
  for (let i = 0; i < n; i++) listPush(list, values[i]);
}
// …`list` mapped by `fn(element, index, list)` into one — and the rest of what Array.prototype does with a function,
// as it does it: the length read once, as the walk begins; a hole (no element of the array's own at an index) skipped,
// told by the `hasOwn` taken as the bundle loaded — never by reading through `Array.prototype`, whose index a page may
// have defined — and kept a hole where the answer keeps its place (`listMap`). Each walks by index, hands the function
// to no method of `Array.prototype`'s a page may have replaced, and builds its answer with no species a page may have
// set (`constructor`). A typed array is walked so too, its length read by %TypedArray%'s getter the bundle took
// (`listLength`), and an answer that keeps its elements is one of its kind; any other `list` — an internal Map or Set,
// a platform object's list — answers by its own method.
const has = objectHasOwn;
// (…an array's length, or a typed array's — what a caller walking an engine's answer by index reads too — and -1 for
// anything else)
export function listLength(list) {
  if (arrayIsArray(list)) return list.length;
  return typedArrayKind(list) === undefined ? -1 : typedArrayLength(list);
}
// (…an answer built by index with no prototype, so no index setter a page defined on `Array.prototype` meets an element
// written — then an Array's, or one of `list`'s kind where `list` is a typed array)
const built = (out, list) => (arrayIsArray(list) ? setPrototypeOf(out, arrayPrototype) : typedArrayOf(typedArrayConstructorOf(list), out));
export function listMap(list, fn) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.map, list, [fn]);
  const out = newList();
  out.length = n;
  for (let i = 0; i < n; i++) if (has(list, i)) out[i] = fn(list[i], i, list);
  return built(out, list);
}
export function listEach(list, fn) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.forEach, list, [fn]);
  for (let i = 0; i < n; i++) if (has(list, i)) fn(list[i], i, list);
  return undefined;
}
export function listFilter(list, fn) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.filter, list, [fn]);
  const out = newList();
  for (let i = 0; i < n; i++) {
    if (!has(list, i)) continue;
    const v = list[i];
    if (fn(v, i, list)) out[out.length] = v;
  }
  return built(out, list);
}
// (…flattened one level, as `flatMap` is: an array answer's own elements, its holes skipped)
export function listFlatMap(list, fn) {
  if (!arrayIsArray(list)) return reflectApply(list.flatMap, list, [fn]);
  const n = list.length, out = newList();
  for (let i = 0; i < n; i++) {
    if (!has(list, i)) continue;
    const r = fn(list[i], i, list);
    if (arrayIsArray(r)) {
      const m = r.length;
      for (let j = 0; j < m; j++) if (has(r, j)) out[out.length] = r[j];
    } else out[out.length] = r;
  }
  return setPrototypeOf(out, arrayPrototype);
}
export function listSome(list, fn) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.some, list, [fn]);
  for (let i = 0; i < n; i++) if (has(list, i) && fn(list[i], i, list)) return true;
  return false;
}
export function listEvery(list, fn) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.every, list, [fn]);
  for (let i = 0; i < n; i++) if (has(list, i) && !fn(list[i], i, list)) return false;
  return true;
}
// (…`find` and `findIndex` visit a hole, as Array.prototype's do, its element undefined)
export function listFind(list, fn) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.find, list, [fn]);
  for (let i = 0; i < n; i++) {
    const v = has(list, i) ? list[i] : undefined;
    if (fn(v, i, list)) return v;
  }
  return undefined;
}
export function listFindIndex(list, fn) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.findIndex, list, [fn]);
  for (let i = 0; i < n; i++) if (fn(has(list, i) ? list[i] : undefined, i, list)) return i;
  return -1;
}
export function listReduce(list, fn, initial) {
  const seeded = arguments.length > 2, n = listLength(list);
  if (n < 0) return reflectApply(list.reduce, list, seeded ? [fn, initial] : [fn]);
  let i = 0, acc;
  if (seeded) acc = initial;
  else {
    while (i < n && !has(list, i)) i++;
    if (i >= n) throw new TypeError('Reduce of empty array with no initial value');
    acc = list[i++];
  }
  for (; i < n; i++) if (has(list, i)) acc = fn(acc, list[i], i, list);
  return acc;
}
// …and `list` sorted — in place, as `sort` sorts it, and stably — by `compare(a, b)` (a number below 0 putting `a`
// first), or by the strings of its elements where none is given; undefined elements after the rest, holes last of all.
export function listSort(list, compare) {
  if (!arrayIsArray(list)) return reflectApply(list.sort, list, compare === undefined ? NO_ARGUMENTS : [compare]);
  const n = list.length, values = newList();
  let undefineds = 0;
  for (let i = 0; i < n; i++) {
    if (!has(list, i)) continue;
    const v = list[i];
    if (v === undefined) undefineds++;
    else values[values.length] = v;
  }
  const order = compare !== undefined ? compare : (a, b) => {
    const x = `${a}`, y = `${b}`;
    return x < y ? -1 : x > y ? 1 : 0;
  };
  // (…a merge sort: stable, as Array.prototype.sort is, and calling nothing of a page's)
  let from = values, to = newList();
  to.length = from.length;
  for (let width = 1; width < from.length; width *= 2) {
    for (let lo = 0; lo < from.length; lo += 2 * width) {
      const mid = lo + width < from.length ? lo + width : from.length, hi = lo + 2 * width < from.length ? lo + 2 * width : from.length;
      let i = lo, j = mid, k = lo;
      while (i < mid && j < hi) to[k++] = order(from[j], from[i]) < 0 ? from[j++] : from[i++];
      while (i < mid) to[k++] = from[i++];
      while (j < hi) to[k++] = from[j++];
    }
    const t = from;
    from = to;
    to = t;
  }
  let k = 0;
  for (; k < from.length; k++) list[k] = from[k];
  for (let u = 0; u < undefineds; u++) list[k++] = undefined;
  for (; k < n; k++) delete list[k];
  return list;
}

// The methods of Array.prototype's that take no function, as the helpers above walk a list: by index, through nothing
// of `Array.prototype`'s, a typed array's length its getter's. (`start` / `end` / `from` as the method takes them: a
// negative one from the end, past the end clamped.)
const clampIndex = (at, n, absent) => {
  if (at === undefined) return absent;
  const i = mathTrunc(+at) || 0;
  if (i < 0) return n + i > 0 ? n + i : 0;
  return i < n ? i : n;
};
// …a copy of its elements `start` up to `end` (an Array, or one of a typed array's kind)…
export function listSlice(list, start, end) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.slice, list, [start, end]);
  const a = clampIndex(start, n, 0), b = clampIndex(end, n, n), out = newList();
  if (b > a) out.length = b - a;
  for (let i = a; i < b; i++) if (has(list, i)) out[i - a] = list[i];
  return built(out, list);
}
// …all of them, in an Array: a list's or a typed array's by index, a Set's members, a Map's `[key, value]` entries and a
// string's code points, as `[...v]` / `Array.from(v)` would have them — the native ones through the forEach the bundle
// took, a bindings' collection or a page's alike — an array-like's by its length, and any other iterable's by its own
// protocol (a page's object, its iterator its own); each mapped by `map(element, index)` where it is given.
export function listFrom(v, map) {
  const out = listFromOf(v);
  if (map !== undefined) for (let i = 0; i < out.length; i++) out[i] = map(out[i], i);
  return out;
}
function listFromOf(v) {
  const n = listLength(v);
  if (n >= 0) {
    const out = newList();
    out.length = n;
    for (let i = 0; i < n; i++) if (has(v, i)) out[i] = v[i];
    return setPrototypeOf(out, arrayPrototype);
  }
  if (typeof v === 'string') return setPrototypeOf(charsOf(v), arrayPrototype);
  const out = newList();
  if (isSet(v)) reflectApply(setForEach, v, [(m) => { out[out.length] = m; }]);
  else if (isMap(v)) reflectApply(mapForEach, v, [(value, key) => { out[out.length] = [key, value]; }]);
  else if (v[Symbol.iterator] == null) {
    // (…an array-like, by its length, as `Array.from` takes one)
    const m = mathTrunc(+v.length) || 0;
    for (let i = 0; i < m; i++) out[i] = v[i];
  } else {
    eachOf(v, (value) => { out[out.length] = value; });
  }
  return setPrototypeOf(out, arrayPrototype);
}
// …and an object of a list's `[key, value]` entries, each its own data property, as `Object.fromEntries` makes one —
// by index, not by the list's iterator.
export function objectFromList(entries) {
  const out = {};
  for (let i = 0; i < entries.length; i++) {
    objectDefineProperty(out, entries[i][0], { __proto__: null, value: entries[i][1], writable: true, enumerable: true, configurable: true });
  }
  return out;
}
// …and each value a page's iterable gives, handed to `fn` as it is given — by the iterable's own protocol, its
// `[Symbol.iterator]` and its iterator's `next` (read once, as GetIterator reads it), a page's object's methods its own to
// answer with, a result no object a TypeError (IteratorNext): Web IDL's and the specs' "iterate", where a value is
// converted as it is read. (webidl.js `toSequence` is the same walk, by the @@iterator a union read; the object test is
// spelled out here, below webidl.js's `isObject`.) `method` is its @@iterator where the caller read it already (GetMethod,
// a spec step of its own), so that it is read once.
export function eachOf(iterable, fn, method = iterable[Symbol.iterator]) {
  const it = reflectApply(method, iterable, NO_ARGUMENTS), next = it.next;
  for (;;) {
    const r = reflectApply(next, it, NO_ARGUMENTS);
    if (r === null || typeof r !== 'object' && typeof r !== 'function') throw new TypeError('Iterator result is not an object');
    if (r.done) return;
    fn(r.value);
  }
}
// …the first index of `v` from `from` on (strict equality, as `indexOf`), and the last at or before `from`…
export function listIndexOf(list, v, from) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.indexOf, list, [v, from]);
  for (let i = clampIndex(from, n, 0); i < n; i++) if (has(list, i) && list[i] === v) return i;
  return -1;
}
export function listLastIndexOf(list, v, from) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.lastIndexOf, list, from === undefined ? [v] : [v, from]);
  let i = from === undefined ? n - 1 : mathTrunc(+from) || 0;
  if (i < 0) i += n;
  else if (i > n - 1) i = n - 1;
  for (; i >= 0; i--) if (has(list, i) && list[i] === v) return i;
  return -1;
}
// …whether it holds `v` (SameValueZero, as `includes`: NaN found; a hole read as undefined)…
export function listIncludes(list, v, from) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.includes, list, [v, from]);
  for (let i = clampIndex(from, n, 0); i < n; i++) {
    const e = list[i];
    if (e === v || (e !== e && v !== v)) return true;
  }
  return false;
}
// …the element at `i` (a negative one from the end)…
export function listAt(list, i) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.at, list, [i]);
  const k = mathTrunc(+i) || 0, at = k < 0 ? n + k : k;
  return at >= 0 && at < n ? list[at] : undefined;
}
// …its elements' strings joined by `separator` (',' where none is given; undefined and null as '')…
export function listJoin(list, separator) {
  const n = listLength(list);
  if (n < 0) return reflectApply(list.join, list, [separator]);
  const sep = separator === undefined ? ',' : `${separator}`;
  let s = '';
  for (let i = 0; i < n; i++) {
    if (i > 0) s += sep;
    const e = list[i];
    if (e !== undefined && e !== null) s += `${e}`;
  }
  return s;
}
// …it and each of `more` in one Array, an array among them by its elements, one level (as `concat`)…
export function listConcat(list, ...more) {
  const out = newList();
  const add = (v) => {
    if (!arrayIsArray(v)) {
      out[out.length] = v;
      return;
    }
    const n = v.length, at = out.length;
    out.length = at + n;
    for (let i = 0; i < n; i++) if (has(v, i)) out[at + i] = v[i];
  };
  add(list);
  for (let i = 0; i < more.length; i++) add(more[i]);
  return setPrototypeOf(out, arrayPrototype);
}
// …one level flatter (an array element's own elements in its place; a hole dropped), `depth` levels where given…
export function listFlat(list, depth = 1) {
  const out = newList();
  const add = (v, d) => {
    const n = v.length;
    for (let i = 0; i < n; i++) {
      if (!has(v, i)) continue;
      if (d > 0 && arrayIsArray(v[i])) add(v[i], d - 1);
      else out[out.length] = v[i];
    }
  };
  add(list, depth);
  return setPrototypeOf(out, arrayPrototype);
}
// …and changed in place: its last element taken off, its first, `items` put first, its order reversed, and
// `deleteCount` elements from `start` taken out (the ones taken out the answer) with `items` put in their place.
export function listPop(list) {
  const n = list.length;
  if (n === 0) return undefined;
  const v = list[n - 1];
  list.length = n - 1;
  return v;
}
export function listShift(list) {
  const n = list.length;
  if (n === 0) return undefined;
  const v = list[0];
  for (let i = 1; i < n; i++) {
    if (has(list, i)) list[i - 1] = list[i];
    else delete list[i - 1];
  }
  list.length = n - 1;
  return v;
}
export function listUnshift(list, ...items) {
  const n = list.length, m = items.length;
  for (let i = n - 1; i >= 0; i--) {
    if (has(list, i)) list[i + m] = list[i];
    else delete list[i + m];
  }
  for (let i = 0; i < m; i++) list[i] = items[i];
  return list.length;
}
export function listReverse(list) {
  for (let i = 0, j = list.length - 1; i < j; i++, j--) {
    const t = list[i];
    list[i] = list[j];
    list[j] = t;
  }
  return list;
}
export function listSplice(list, start, deleteCount, ...items) {
  const n = list.length, a = clampIndex(start, n, 0);
  const count = arguments.length < 3 ? n - a : mathMax(0, mathMin(mathTrunc(+deleteCount) || 0, n - a));
  const removed = newList();
  for (let i = 0; i < count; i++) removed[i] = list[a + i];
  const tail = newList();
  for (let i = a + count; i < n; i++) tail[tail.length] = list[i];
  list.length = a;
  for (let i = 0; i < items.length; i++) list[list.length] = items[i];
  for (let i = 0; i < tail.length; i++) list[list.length] = tail[i];
  return setPrototypeOf(removed, arrayPrototype);
}

// How the realm runs a page's classic script (bridge.entry.js): as a classic Script of the realm in the engine
// (script.rs `runClassicScript`) — a body past the bytecode-cache threshold the isolate meets for the first time compiled
// from the code the host's cache keeps of it (`codeCacheOf`, the host fn attached as the host installs it: v8_runtime.rb
// `install_run_script_dispatcher`), told stale where the engine refuses that (`codeCacheStale`); one met before found in
// the isolate's compilation cache, where that compile left its code (`scriptCompiledBefore`) — the host fns and the
// threshold it runs by the last install's, a realm kept for a next document installed again.
let codeCacheOf = null, codeCacheStale = null, runThreshold = Infinity;
// (…its record carrying the referring script `referring` its `import()`s name: script.rs `scriptEnter`)
export function runScript(label, body, referring = 0) {
  label ||= 'csim-eval';
  if (body.length < runThreshold || dom.scriptCompiledBefore(label, body.length)) return dom.runClassicScript(label, body, referring);
  dom.runClassicScript(label, body, referring, codeCacheOf(label, body), () => codeCacheStale(label, body));
}
hostSteps.installRunScript = (threshold) => {
  codeCacheOf = hostObject.scriptCodeCache;
  codeCacheStale = hostObject.scriptCodeCacheStale;
  runThreshold = threshold;
};

// The realm's `Function.prototype.toString`: `function NAME() { [native code] }` for a platform function — any the
// snapshot's script made, the bindings' every interface object, operation, accessor and step a page can come to hold, a
// frame's or a worker's alike (dom.rs `isPlatformFunction`) — as a browser answers for its own, whose source is no
// page's to read; an inline event handler's as HTML has it made (`HandlerFunction`); the engine's own answer for any
// other function, a page's as it wrote it, a builtin's; and its TypeError for what is no function.
const functionToString = Function.prototype.toString;
const platformToString = named({
  toString() {
    if (dom !== undefined && dom.isPlatformFunction(this)) {
      const own = objectGetOwnPropertyDescriptor(this, 'name');
      return `function ${own !== undefined && typeof own.value === 'string' ? own.value : ''}() { [native code] }`;
    }
    return handlerSourceOf(this) ?? reflectApply(functionToString, this, NO_ARGUMENTS);
  }
}.toString, 'toString');
export function installPlatformToString() {
  objectDefineProperty(Function.prototype, 'toString', { __proto__: null, value: platformToString, writable: true, enumerable: false, configurable: true });
}

// The engine of the realm whose global `global` is — this realm's own, or another's a window of which this realm's code
// holds (a frame's, an opener's, a worker's): its raw global, as a WindowProxy keeps no private key of the window's.
export const engineOf = (global) => (global === globalThis ? dom : dom.engineOf(global));

// The window a WindowProxy is of — any realm's proxy (platform-globals.js `frameWindowProxyFor`), unwrapped by the step
// it was stamped with, a private field of the proxy: no trap of its runs, no name a page could define answers (every
// realm is made from the one snapshot, which shares the class's private names between them) — or `o` itself: a raw
// window, or anything else, told apart by a brand check as cheap as the property miss it replaced.
export let markWindowProxy, isWindowProxy, rawWindowOf;
class Stamp {
  constructor(o) {
    return o;
  }
}
// The source text of an inline event handler's function, `function onclick(event) {…}` — not the one it was compiled from,
// where that name would be bound to the function itself (events.js `compileHandler`) — or undefined for any other value.
export let markHandlerSource;
let handlerSourceOf;
class HandlerFunction extends Stamp {
  #source;
  constructor(fn, source) {
    super(fn);
    this.#source = source;
  }
  static {
    markHandlerSource = (fn, source) => new HandlerFunction(fn, source);
    handlerSourceOf = (fn) => (typeof fn === 'function' && #source in fn ? fn.#source : undefined);
  }
}
class WindowProxyUnwrap extends Stamp {
  #unwrap;
  constructor(proxy, unwrap) {
    super(proxy);
    this.#unwrap = unwrap;
  }
  static {
    markWindowProxy = (proxy, unwrap) => new WindowProxyUnwrap(proxy, unwrap);
    isWindowProxy = (o) => typeof o === 'object' && o !== null && #unwrap in o;
    rawWindowOf = (o) => (typeof o === 'object' && o !== null && #unwrap in o ? o.#unwrap() : o);
  }
}
// The realm's HOOKS: what one module of its bindings installs for another that cannot import it (an import cycle, an
// order of initialisation), what another realm's bindings call or read of it — its WindowProxy cache's eviction and
// retargeting, its proxy of a window, its event loop's steps, its document's teardown, its window's state (`document`,
// `status`, `event`) — and its window's parent and top as the host made it (`setParentRealm`: its own until then, a
// top-level window's for good). A module binding, and kept with its global as a private field (`hooksOf`), which no name
// of the global's answers: a page reaches none of them, nor the raw globals they take and give — none of the bindings'
// own is a property of any global (spec/internal_members_hidden_spec.rb) — and no script of the frame's or of another
// window's can name another window its parent or top ([LegacyUnforgeable] `parent` / `top`, location's
// `ancestorOrigins`).
export const realmHooks = { __proto__: null, parent: globalThis, top: globalThis, steps: hostSteps };
export let hooksOf;
// …and whether `o` is a window: a realm's global, or a WindowProxy.
export let isWindow;
let stampRealmHooks;
class RealmHooks extends Stamp {
  #hooks;
  constructor(global, hooks) {
    super(global);
    this.#hooks = hooks;
  }
  static {
    hooksOf = (g) => {
      if (g === globalThis) return realmHooks;
      try { return g.#hooks; } catch { return undefined; }
    };
    isWindow = (o) => isWindowProxy(o) || (typeof o === 'object' && o !== null && #hooks in o);
    stampRealmHooks = () => new RealmHooks(globalThis, realmHooks);
  }
}
// …the parent and the top of the window whose raw global `win` is (WindowProxies, where another realm's): undefined for
// what is no realm's global.
export const parentOf = (win) => hooksOf(win)?.parent;
export const topOf = (win) => hooksOf(win)?.top;
// …and the host's steps of that realm (`hostSteps`), which its bindings call one another's by as the host does — a
// frame's resize steps, a traversal applied in another window — undefined for what is no realm's global
export const stepsOf = (win) => hooksOf(win)?.steps;
// Each child realm's global — the realms the event loop steps beside this one (`steppedRealms`): `cb(global)` until
// one answers anything but undefined, which is the answer (the blob-store and worker-delivery searches).
export function eachChildRealm(cb) {
  if (dom.childFrames[0] === 0) return undefined;
  const ids = dom.steppedRealms();
  for (let i = 0; i < ids.length; i++) {
    const g = realmGlobalOf(ids[i]);
    if (!g) continue;
    let r;
    try { r = cb(g); } catch (_) { r = undefined; }
    if (r !== undefined) return r;
  }
  return undefined;
}
// The global of realm `id` of this isolate — raw, whatever its origin: the bindings' alone to hold — or null.
export function realmGlobalOf(id) {
  if (id == null) return null;
  try { return hostNamespace.contextGlobal(id) || null; } catch { return null; }
}
// The realm whose global `o` is — a raw global, not a WindowProxy (a JS Proxy is its creator's, the observer's) — by
// the realm the engine stamped it with, as of now (a realm reset away has another global, a realm dropped none): null
// for anything else.
export function realmOfGlobal(o) {
  if (o === globalThis) return dom.realmId;
  if (o === null || typeof o !== 'object') return null;
  const id = dom.realmOfGlobal(o);
  return id !== undefined && realmGlobalOf(id) === o ? id : null;
}
// Same origin-domain iff the realm of the raw window `raw` has THIS realm's document origin and `document.domain`
// state — by their keys, the engine's (realm_location.rs `sameOriginDomainRealm`) — what HTML asks of a script reaching
// another window's members (IsPlatformObjectSameOrigin), a frame's `contentDocument` and a window's `frameElement`. Fail
// CLOSED (cross-origin) for what is no raw window, and for a realm dropped. Module functions, as every security decision
// is: no global a page could replace.
export function isSameOriginDomainWindow(raw) {
  const realm = realmOfGlobal(raw);
  return realm !== null && dom.sameOriginDomainRealm(realm);
}
